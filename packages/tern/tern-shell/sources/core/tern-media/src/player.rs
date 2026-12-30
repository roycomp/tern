// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The player: one control thread that takes the commands, and per file a session of four
//! threads joined by bounded queues (docs/tern-shell/architecture.md, "Threads"):
//!
//! - demux: reads packets, routes them to the video and audio queues;
//! - decode: video packets to DRM PRIME frames (hardware) or frames copied into scanout
//!   buffers (software; late ones dropped here), into the frame queue;
//! - audio: packets to IEC 61937 bursts (or decoded to LPCM) to ALSA, and the clock from
//!   its delay;
//! - present: one commit per refresh, the frame the clock asks for;
//! - text (a file with text subtitles, when a renderer exists): renders them ahead of the
//!   picture (`crate::text`).
//!
//! Every queue item carries the generation it belongs to; a seek starts a new generation, and
//! each thread drops what is older.
//!
//! One file after another: an open while a file plays, or within [`HOLD`] of the end of one
//! said to be followed ([`Player::set_followed`]), finds the last file's output kept
//! (`tern_display::Display::hold_output`: the plane off, its frames released), so files that
//! want the same output follow each other without a mode change. Every other end restores the
//! UI mode at once.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tern_core::audio;
use tern_core::chapters::{self, ChapterJump, ChapterStep};
use tern_core::hdr::HdrMetadata;
use tern_core::iec61937::Eld;
use tern_core::kept::{self, KeptKind, KeptSub};
use tern_core::mode::{self, ModeMatch, ModePolicy, ModeTiming};
use tern_core::readonly;
use tern_core::settings::{HdrPolicy, KeepAlive, SeekMode, Settings};
use tern_core::status::{
    AudioDelivery, Counters, DisplayInfo, Dropped, Dynamic, Failure, FailureKind, Fallback,
    OutputInfo, OutputMode, PlayerControl, PlayerEvent, PlayerState, PlayerStatus, SdrReason,
    SubtitleFailure, SubtitleInfo, TrackKind, TrackRefusal, VideoInfo,
};
use tern_core::subfile::ExternalSub;
use tern_core::subtitle::{
    self, FontFile, Selection, SubtitleMode, SubtitleStream, SubtitleTrack, TextRenderer,
};
use tern_core::sync::{
    self, AudioClockSnapshot, Decision, FlipTracker, KeepReason, PlaybackClock, Scheduler,
    SchedulerConfig, VblankGrid,
};
use tern_display::{Display, DisplayError, OutputRequest, OutputState, VideoColour};

use crate::backend::*;
use crate::beside;
use crate::choose;
use crate::queue::{Pop, Queue};
use crate::soft::{self, DecodeTimes, Governor};
use crate::subs::{Cues, Stage};
use crate::text::{self, TextFeed, TextMsg, TextSetup};

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("player: {}", format!($($arg)*)) };
}

const VIDEO_PACKETS: usize = 96;
/// 3.4 s of TrueHD, 2 min of AC3 (small in tests, so a queue nobody empties fills fast).
const AUDIO_PACKETS: usize = if cfg!(test) { 512 } else { 4096 };
const STEP: Duration = Duration::from_millis(50);
/// The commands other than seeks the control thread takes off the channel early (folding
/// seeks, or while a seek waits for its first frame): as many as the channel holds, so a
/// flood still meets `Busy` ([`take_waiting`]).
const QUEUE: usize = 16;
/// The least time from one seek's start to the next. A held key repeats every 100-200 ms;
/// each seek of the Pi's hardware decoder opens a new one, whose buffers (6 frames of 20 MiB
/// at 4K) come from CMA while the last one's are still referenced: at that pace 11 seeks in
/// 2 s ran CMA out of memory on the Pi and left FFmpeg's decoder stuck. Seeks asked meanwhile
/// fold into one, to the last target.
const SEEK_SPACING: Duration = Duration::from_millis(500);
/// How long a seek waits for its first frame before it fails the file.
const SEEK_PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 4 } else { 10 });
/// How long the end of a file waits for its threads all together; a thread stuck past it (a
/// decoder inside FFmpeg that never returns) is left behind, so the screen comes back and
/// the next file can open.
const JOIN_PATIENCE: Duration = Duration::from_secs(3);
/// How long the output of a file that played to its end is kept for the next one to open
/// ([`Player::set_followed`]).
pub(crate) const HOLD: Duration = Duration::from_millis(500);
/// The decode thread's name: the one thread whose being left behind holds a device.
const DECODE: &str = "decode";

fn ms(us: i64) -> String {
    format!("{:.1} ms", us as f64 / 1000.0)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // panics abort the binary; in tests the data stays consistent (one change per lock)
    m.lock().unwrap_or_else(|e| e.into_inner())
}

enum Item<P> {
    Packet {
        generation: u64,
        meta: PacketMeta,
        pkt: P,
    },
    End {
        generation: u64,
    },
}

impl<P> Item<P> {
    fn generation(&self) -> u64 {
        match self {
            Item::Packet { generation, .. } | Item::End { generation } => *generation,
        }
    }
}

enum FrameItem {
    Frame {
        generation: u64,
        pts_us: i64,
        decoded: Decoded,
    },
    End {
        generation: u64,
    },
}

impl FrameItem {
    fn generation(&self) -> u64 {
        match self {
            FrameItem::Frame { generation, .. } | FrameItem::End { generation } => *generation,
        }
    }
}

/// Where a session's playback stands; every thread reads it, few write it.
#[derive(Clone, Copy, Debug, Default)]
struct Timeline {
    generation: u64,
    /// Before the first frame of the generation is shown and the audio is buffered.
    priming: bool,
    /// The pts of the generation's first frame, once shown.
    start_us: Option<i64>,
    /// After a seek: frames before this are decoded but not shown.
    target_us: Option<i64>,
    clock: PlaybackClock,
    /// Times the audio took back a clock it had published (a hand-over that ran dry): the
    /// presenter places its frames afresh on the next clock, as at a start, whether or not it
    /// saw the clock stand in between.
    clock_restarts: u32,
    paused: bool,
    audio_ready: bool,
    audio_ended: bool,
    video_ended: bool,
}

struct Shared<P> {
    /// Wakes the control thread when the session's outcome may have changed.
    bell: Bell,
    stop: AtomicBool,
    generation: AtomicU64,
    tl: Mutex<Timeline>,
    video_q: Queue<Item<P>>,
    audio_q: Queue<Item<P>>,
    frames: Queue<FrameItem>,
    seek_req: Mutex<Option<(u64, i64)>>,
    failure: Mutex<Option<Failure>>,
    /// The player's events, for what a session's threads report themselves (the sink failing).
    events: Sender<PlayerEvent>,
    corrupt: AtomicU64,
    decode_errors: AtomicU64,
    /// Frames a software decoder was too slow for: dropped late, or skipped while it caught
    /// up.
    late_drops: AtomicU64,
    underruns: AtomicU64,
    status: Arc<Mutex<PlayerStatus>>,
    has_audio: AtomicBool,
    /// The demuxer drops the audio stream's packets: no sink, or it failed.
    audio_drop: AtomicBool,
    start_us: i64,
    /// Subtitle pictures by time, filled by the demux and text threads, read by the
    /// presenter.
    cues: Arc<Cues>,
    /// A change of subtitle track for the demux thread (the inner `None`: off), with the
    /// position it is made at.
    sub_req: Mutex<Option<(Option<SubtitleTrack>, i64)>>,
    /// Subtitles got online for the demux thread to know of; put here before the change that
    /// names one.
    sub_new: Mutex<Vec<Added>>,
    /// A change of audio stream for the demux thread, taken with the next seek.
    audio_req: Mutex<Option<Option<usize>>>,
    /// The audio thread is to end (a change of audio stream).
    audio_stop: AtomicBool,
    /// [`PlayerControl::release_audio`]: no keep-alive until the next play.
    audio_release: AtomicBool,
    /// When the last play command came (the display's clock, µs): the journal's resume time.
    played_at_us: AtomicI64,
    /// The file's output is set: subtitle colours can be mapped for it.
    output_set: AtomicBool,
    /// Subtitle packets wait for the output.
    subs_waiting: AtomicBool,
    /// The vblanks as the presenter last saw them: a clock that starts or restarts is placed
    /// on them (`sync::VblankGrid`).
    grid: Mutex<Option<VblankGrid>>,
    /// A frame of the content as the presenter last showed it (generation, pts): the clock
    /// is placed by it, not by the generation's first frame. Frames are a fraction of a µs
    /// longer than the grid's whole-µs period, which counted from the start puts the frames
    /// half a refresh off after 44 minutes at 23.976 (7 at 59.94).
    anchor: Mutex<Option<(u64, i64)>>,
}

impl<P> Shared<P> {
    /// The pts of a frame of `t`'s generation to place a clock by: the frame last shown, or
    /// the generation's first before one is.
    fn anchor_for(&self, t: &Timeline) -> Option<i64> {
        match *lock(&self.anchor) {
            Some((generation, pts)) if generation == t.generation => Some(pts),
            _ => t.start_us,
        }
    }

    /// A system clock just set where playback stands (a resume, a start without audio, the
    /// audio given up), moved by at most half a refresh so that the frames of `t`'s
    /// generation fall due on vblanks; as it is without a grid or a frame to go by. The audio
    /// that joins it later starts when it reaches the audio's first frame, so the shift is
    /// absorbed there and the two stay in step.
    fn on_grid(&self, t: &Timeline, clock: PlaybackClock) -> PlaybackClock {
        let grid = *lock(&self.grid);
        match (clock, grid, self.anchor_for(t)) {
            (PlaybackClock::Free { media_us, mono_us }, Some(g), Some(frame)) => {
                PlaybackClock::Free {
                    media_us: media_us + g.shift_for(mono_us, media_us, frame),
                    mono_us,
                }
            }
            _ => clock,
        }
    }

    fn tl(&self) -> Timeline {
        *lock(&self.tl)
    }

    fn update(&self, f: impl FnOnce(&mut Timeline)) {
        let ended = {
            let mut t = lock(&self.tl);
            let was = (t.video_ended, t.audio_ended);
            f(&mut t);
            (t.video_ended, t.audio_ended) != was
        };
        if ended {
            self.bell.ring();
        }
    }

    /// [`Shared::update`] by a thread working for `generation`: nothing if a seek has made
    /// another since (what the thread found is about the old position).
    fn update_for(&self, generation: u64, f: impl FnOnce(&mut Timeline)) {
        let ended = {
            let mut t = lock(&self.tl);
            if t.generation != generation {
                return;
            }
            let was = (t.video_ended, t.audio_ended);
            f(&mut t);
            (t.video_ended, t.audio_ended) != was
        };
        if ended {
            self.bell.ring();
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn fail(&self, what: Failure) {
        log!("failed: {}", what.text);
        lock(&self.failure).get_or_insert(what);
        self.bell.ring();
    }

    fn sleep(&self, d: Duration) {
        if !self.stopped() {
            thread::sleep(d);
        }
    }
}

enum Command {
    /// The settings for the files opened after it (the settings screen's, at each change).
    Configure(Box<Settings>),
    Open(PathBuf),
    Play,
    Pause,
    /// The audio kept alive while paused closes now; the next play opens it again.
    ReleaseAudio,
    Seek(f64, bool),
    Chapter(ChapterStep),
    CycleSubtitles,
    CycleAudio,
    SelectAudio(usize),
    SelectSubtitles(usize),
    SetSubtitleMode(SubtitleMode),
    AddSubtitle(PathBuf),
    /// Another file is to follow the one playing ([`Player::set_followed`]).
    Followed(bool),
    Stop,
    Quit,
    /// A session's outcome may have changed ([`Bell`]): nothing to do but look.
    Wake,
}

/// How a session's threads wake the control thread, which otherwise sleeps until a command
/// comes: a [`Command::Wake`] on its channel when the outcome may have changed (a failure,
/// the end of the video or the audio). At most one is on its way at a time: the control
/// thread [`Bell::answer`]s just before it looks at the outcome, and a ring after that
/// sends again. A ring that finds the channel full is not needed (the control thread has
/// commands to take and looks after each); one that finds it closed has no one to wake.
#[derive(Clone)]
struct Bell {
    tx: SyncSender<Command>,
    rung: Arc<AtomicBool>,
}

impl Bell {
    fn new(tx: SyncSender<Command>) -> Bell {
        Bell {
            tx,
            rung: Arc::new(AtomicBool::new(false)),
        }
    }

    fn ring(&self) {
        if !self.rung.swap(true, Ordering::AcqRel) {
            let _ = self.tx.try_send(Command::Wake);
        }
    }

    /// The control thread is about to look: the next ring sends.
    fn answer(&self) {
        self.rung.swap(false, Ordering::AcqRel);
    }
}

/// The player for the program: commands go to its control thread and never block.
pub struct Player {
    tx: SyncSender<Command>,
    status: Arc<Mutex<PlayerStatus>>,
    control: Option<JoinHandle<()>>,
    /// The last command given wasn't taken, and why ([`PlayerControl::dropped`]).
    dropped: Option<Dropped>,
    display: Arc<Display>,
    /// [`Ctx::kept`].
    kept: Arc<AtomicBool>,
    /// The control thread's turns of its loop, for the tests.
    #[cfg(test)]
    turns: Arc<AtomicU64>,
}

struct Ctx<B: Backend> {
    backend: Arc<B>,
    display: Arc<Display>,
    settings: Arc<Settings>,
    status: Arc<Mutex<PlayerStatus>>,
    /// The status's display is one kept for the next file, not a playing file's: true for as
    /// long as the display holds it (`Display::output_held`), which may give it up by itself
    /// (a new sink, another UI mode). Changed under the status's lock.
    kept: Arc<AtomicBool>,
    events: Sender<PlayerEvent>,
    bell: Bell,
    #[cfg(test)]
    turns: Arc<AtomicU64>,
}

impl Player {
    /// Starts the control thread. `events` gets `Started`, `Ended`, `Failed` and
    /// `ModeChanged` as they happen.
    pub fn new<B: Backend>(
        backend: Arc<B>,
        display: Arc<Display>,
        settings: Settings,
        events: Sender<PlayerEvent>,
    ) -> std::io::Result<Player> {
        let (tx, rx) = mpsc::sync_channel(16);
        let status = Arc::new(Mutex::new(PlayerStatus::default()));
        let kept = Arc::new(AtomicBool::new(false));
        #[cfg(test)]
        let turns = Arc::new(AtomicU64::new(0));
        let ctx = Ctx {
            backend,
            display: display.clone(),
            settings: Arc::new(settings),
            status: status.clone(),
            kept: kept.clone(),
            events,
            bell: Bell::new(tx.clone()),
            #[cfg(test)]
            turns: turns.clone(),
        };
        let control = thread::Builder::new()
            .name("player".into())
            .spawn(move || control_loop(ctx, rx))?;
        Ok(Player {
            tx,
            status,
            control: Some(control),
            dropped: None,
            display,
            kept,
            #[cfg(test)]
            turns,
        })
    }

    /// How many times the control thread has gone round its loop.
    #[cfg(test)]
    pub(crate) fn turns(&self) -> u64 {
        self.turns.load(Ordering::Relaxed)
    }

    /// Puts a command on the queue, or records why it couldn't ([`PlayerControl::dropped`]:
    /// the caller reports it, once).
    fn send(&mut self, c: Command) {
        self.dropped = match self.tx.try_send(c) {
            Ok(()) => None,
            Err(TrySendError::Full(_)) => Some(Dropped::Busy),
            Err(TrySendError::Disconnected(_)) => Some(Dropped::Stopped),
        };
    }
}

impl PlayerControl for Player {
    fn open(&mut self, path: &Path) {
        self.send(Command::Open(path.to_path_buf()));
    }
    fn play(&mut self) {
        self.send(Command::Play);
    }
    fn pause(&mut self) {
        self.send(Command::Pause);
    }
    fn seek(&mut self, seconds: f64, relative: bool) {
        if seconds.is_finite() {
            self.send(Command::Seek(seconds, relative));
        } else {
            self.dropped = None;
        }
    }
    fn chapter(&mut self, step: ChapterStep) {
        self.send(Command::Chapter(step));
    }
    fn stop(&mut self) {
        self.send(Command::Stop);
    }
    /// The HDMI audio kept alive through a pause (`Settings::audio_keep_alive`) closes now,
    /// as the limit would close it: for the TV's standby, so the receiver may sleep too. It
    /// stays closed until the next play; a pause after that one keeps it alive again.
    fn release_audio(&mut self) {
        self.send(Command::ReleaseAudio);
    }
    /// Whether another file is to follow the one playing, or being opened (off at each
    /// open): said by the caller as soon as it knows, as often as it likes. A file followed
    /// that plays to its end leaves the screen in its output, the video plane off, for the
    /// open that comes within [`HOLD`] of its `Ended`: a next file that wants the same output
    /// then plays without a mode change. When none comes, or a stop does, the UI mode is
    /// restored after all, told with a `ModeChanged`. Without it, the UI mode is back before
    /// `Ended`. (An open while a file plays keeps the output by itself.)
    fn set_followed(&mut self, followed: bool) {
        self.send(Command::Followed(followed));
    }
    fn status(&self) -> PlayerStatus {
        let st = lock(&self.status);
        let mut now = st.clone();
        // a kept output the display has given up since
        if self.kept.load(Ordering::Acquire) && !self.display.output_held() {
            (now.display, now.output) = (None, None);
        }
        now
    }
    fn configure(&mut self, settings: &Settings) {
        self.send(Command::Configure(Box::new(settings.clone())));
    }
    fn cycle_subtitles(&mut self) {
        self.send(Command::CycleSubtitles);
    }
    fn cycle_audio(&mut self) {
        self.send(Command::CycleAudio);
    }
    fn select_audio(&mut self, index: usize) {
        self.send(Command::SelectAudio(index));
    }
    fn select_subtitles(&mut self, index: usize) {
        self.send(Command::SelectSubtitles(index));
    }
    fn set_subtitle_mode(&mut self, mode: SubtitleMode) {
        self.send(Command::SetSubtitleMode(mode));
    }
    fn add_subtitle(&mut self, path: &Path) {
        self.send(Command::AddSubtitle(path.to_path_buf()));
    }
    fn dropped(&mut self) -> Option<Dropped> {
        self.dropped.take()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // a blocking send: the control thread takes the commands before it as they come
        let _ = self.tx.send(Command::Quit);
        if let Some(t) = self.control.take()
            && t.join().is_err()
        {
            log!("the control thread panicked");
        }
    }
}

fn set_state<B: Backend>(ctx: &Ctx<B>, state: PlayerState) {
    lock(&ctx.status).state = state;
}

/// The commands that end the file playing: a seek before one of them is given up.
fn ends_session(c: &Command) -> bool {
    matches!(c, Command::Stop | Command::Open(_) | Command::Quit)
}

/// What came on the channel meanwhile, onto `pending`; a closed channel is a `Quit`. Seeks
/// and chapter steps are taken however many come (they fold into one, or are given up for a
/// stop), so a stop or an open behind a held key's repeats is seen at once; of the other
/// commands at most [`QUEUE`] wait here, so a flood of them still meets `Busy`.
fn take_waiting(rx: &Receiver<Command>, pending: &mut VecDeque<Command>) {
    let is_move = |c: &Command| matches!(c, Command::Seek(..) | Command::Chapter(_));
    while pending.iter().filter(|c| !is_move(c)).count() < QUEUE {
        match rx.try_recv() {
            // the caller looks at the outcome when it's done
            Ok(Command::Wake) => {}
            Ok(c) => pending.push_back(c),
            Err(mpsc::TryRecvError::Empty) => break,
            Err(mpsc::TryRecvError::Disconnected) => {
                if !pending.iter().any(|c| matches!(c, Command::Quit)) {
                    pending.push_back(Command::Quit);
                }
                break;
            }
        }
    }
}

/// The output of a file that played to its end, kept for the next one.
struct Hold {
    until: Instant,
    output: OutputState,
}

impl Hold {
    /// No file took it: the UI mode comes back. The file's end was told already, with the
    /// screen as it was, so the change is told by itself.
    fn end<B: Backend>(self, ctx: &Ctx<B>, why: &str) {
        log!("no file follows in the last one's output ({why})");
        restore_ui(ctx);
        if !same_output(&self.output, &ctx.display.output()) {
            let _ = ctx.events.send(PlayerEvent::ModeChanged);
        }
    }
}

/// The screen as the UI had it (no modeset when the display went there by itself while an
/// output was kept); the status then has no display set for a file.
fn restore_ui<B: Backend>(ctx: &Ctx<B>) {
    match ctx.display.restore_ui() {
        Ok(()) => log!("display back to the UI mode in SDR"),
        Err(e) => log!("can't restore the UI mode: {e}"),
    }
    let mut st = lock(&ctx.status);
    st.display = None;
    st.output = None;
    ctx.kept.store(false, Ordering::Release);
}

fn control_loop<B: Backend>(mut ctx: Ctx<B>, rx: Receiver<Command>) {
    let mut session: Option<Session<B>> = None;
    // the last file's output, kept a moment for the next: the one thing that ends by the
    // clock here
    let mut hold: Option<Hold> = None;
    // commands taken off the channel early, in order: they go first
    let mut pending: VecDeque<Command> = VecDeque::new();
    loop {
        #[cfg(test)]
        ctx.turns.fetch_add(1, Ordering::Relaxed);
        // nothing comes by itself: a command, or a session's thread ringing ([`Bell`])
        let left = hold
            .as_ref()
            .map(|h| h.until.saturating_duration_since(Instant::now()));
        let next = match (pending.pop_front(), left) {
            (Some(c), _) => Ok(c),
            (None, None) => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            (None, Some(left)) => rx.recv_timeout(left),
        };
        let cmd = match next {
            Ok(c) => c,
            Err(RecvTimeoutError::Disconnected) => Command::Quit,
            Err(RecvTimeoutError::Timeout) => {
                if let Some(h) = hold.take() {
                    h.end(&ctx, "none was opened in time");
                }
                continue;
            }
        };
        match cmd {
            Command::Configure(settings) => {
                // a session holds its own copy: only the next open sees these
                if *ctx.settings != *settings {
                    log!("settings for the next file: {}", settings.describe());
                    ctx.settings = Arc::new(*settings);
                }
            }
            Command::Open(path) => {
                if let Some(s) = session.take() {
                    s.finish(&ctx, true);
                }
                // what is kept, the open takes or gives back
                hold = None;
                session = Session::open(&ctx, &path);
            }
            Command::Followed(followed) => {
                if let Some(s) = &mut session
                    && s.followed != followed
                {
                    log!(
                        "{}",
                        if followed {
                            "another file follows this one: its output is kept at the end"
                        } else {
                            "no file follows this one"
                        }
                    );
                    s.followed = followed;
                }
            }
            Command::Play => {
                if let Some(s) = &mut session {
                    s.sh.audio_release.store(false, Ordering::Release);
                    s.pause(&ctx, false);
                    let _ = ctx.events.send(PlayerEvent::Resumed);
                }
            }
            Command::Pause => {
                if let Some(s) = &mut session {
                    s.pause(&ctx, true);
                    let _ = ctx.events.send(PlayerEvent::Paused);
                }
            }
            Command::ReleaseAudio => {
                if let Some(s) = &session {
                    s.sh.audio_release.store(true, Ordering::Release);
                }
            }
            c @ (Command::Seek(..) | Command::Chapter(_)) => {
                if let Some(s) = &mut session {
                    s.moves(&ctx, c, &rx, &mut pending);
                }
            }
            // each track command is answered, in order (no file: no tracks)
            Command::CycleSubtitles => {
                let done = match &mut session {
                    Some(s) => {
                        s.cycle_subtitles(&ctx);
                        Ok(TrackKind::Subtitles)
                    }
                    None => Err(TrackRefusal::NoSuchTrack),
                };
                let _ = ctx.events.send(PlayerEvent::TrackDone(done));
            }
            Command::CycleAudio => {
                let done = match &mut session {
                    Some(s) => {
                        s.cycle_audio(&ctx);
                        Ok(TrackKind::Audio)
                    }
                    None => Err(TrackRefusal::NoSuchTrack),
                };
                let _ = ctx.events.send(PlayerEvent::TrackDone(done));
            }
            Command::SelectAudio(index) => {
                let done = match &mut session {
                    Some(s) => s.select_audio(&ctx, index),
                    None => Err(TrackRefusal::NoSuchTrack),
                };
                let _ = ctx.events.send(PlayerEvent::TrackDone(done));
            }
            Command::SelectSubtitles(index) => {
                let done = match &mut session {
                    Some(s) => s.select_subtitles(&ctx, index),
                    None => Err(TrackRefusal::NoSuchTrack),
                };
                let _ = ctx.events.send(PlayerEvent::TrackDone(done));
            }
            Command::SetSubtitleMode(mode) => {
                let done = match &mut session {
                    Some(s) => {
                        s.set_subtitle_mode(&ctx, mode);
                        Ok(TrackKind::Subtitles)
                    }
                    None => Err(TrackRefusal::NoSuchTrack),
                };
                let _ = ctx.events.send(PlayerEvent::TrackDone(done));
            }
            Command::AddSubtitle(path) => {
                let done = match &mut session {
                    Some(s) => s.add_subtitle(&ctx, &path),
                    None => Err(TrackRefusal::NoSuchTrack),
                };
                let _ = ctx.events.send(PlayerEvent::SubtitleAdded(done));
            }
            Command::Stop => {
                if let Some(s) = session.take() {
                    s.finish(&ctx, false);
                    set_state(&ctx, PlayerState::Idle);
                    let _ = ctx.events.send(PlayerEvent::Stopped);
                }
                if let Some(h) = hold.take() {
                    h.end(&ctx, "a stop");
                }
            }
            Command::Quit => {
                if let Some(s) = session.take() {
                    s.finish(&ctx, false);
                    set_state(&ctx, PlayerState::Idle);
                }
                if let Some(h) = hold.take() {
                    h.end(&ctx, "the player ends");
                }
                return;
            }
            Command::Wake => {}
        }
        ctx.bell.answer();
        let outcome = session.as_ref().and_then(|s| s.outcome());
        if let Some(mut outcome) = outcome {
            let left = match session.take() {
                Some(s) => {
                    let keep = s.followed && outcome.is_ok();
                    s.finish(&ctx, keep)
                }
                None => Vec::new(),
            };
            if left.contains(&DECODE) {
                // the file's end carries it, typed: the core restarts the program for it
                let what = match outcome {
                    Ok(()) => "the file played to its end".to_string(),
                    Err(e) => e.text,
                };
                outcome = Err(Failure::new(
                    FailureKind::LeftBehind,
                    None,
                    format!(
                        "{what}; its {} thread didn't stop and was left behind",
                        left.join(" and ")
                    ),
                ));
            }
            match outcome {
                Ok(()) => {
                    log!("ended");
                    set_state(&ctx, PlayerState::Ended);
                    hold = ctx.display.output_held().then(|| Hold {
                        until: Instant::now() + HOLD,
                        output: ctx.display.output(),
                    });
                    let _ = ctx.events.send(PlayerEvent::Ended);
                }
                Err(e) => {
                    set_state(&ctx, PlayerState::Failed(e.text.clone()));
                    let _ = ctx.events.send(PlayerEvent::Failed(e));
                }
            }
        }
    }
}

struct Session<B: Backend> {
    sh: Arc<Shared<B::Packet>>,
    threads: Vec<(&'static str, JoinHandle<()>)>,
    info: MediaInfo,
    frame_us: i64,
    /// What subtitles show, and the forced-only choice the subtitle key steps through.
    subtitles: Selection,
    forced: Option<SubtitleTrack>,
    /// The subtitle key changed the choice (an audio change then leaves it).
    subtitles_chosen: bool,
    /// The subtitle files beside the media, then those got online.
    externals: Vec<SubFile>,
    /// The film's folder of subtitles got online (there or not); none when the film can't be
    /// looked at.
    kept: Option<PathBuf>,
    /// Every audio stream's parameters, for a change of stream.
    audio_params: Vec<(usize, Arc<B::Params>)>,
    /// The audio stream playing, and the sink's ELD it was chosen with.
    audio: Option<usize>,
    eld: Option<Eld>,
    /// A text renderer is lent to this file.
    text_ready: bool,
    /// The text thread's queue (closed to end it).
    text_q: Option<text::TextRx>,
    /// When the last seek started ([`SEEK_SPACING`]).
    last_seek: Option<Instant>,
    /// A chapter step in a file without chapters, in seconds.
    step_without: f64,
    /// Another file is to follow at its end ([`Player::set_followed`]).
    followed: bool,
}

impl<B: Backend> Session<B> {
    fn open(ctx: &Ctx<B>, path: &Path) -> Option<Session<B>> {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        {
            // the last file's output, kept for this one: the display says what it is until
            // this file's is set
            let display = ctx.display.output_held().then(|| ctx.display.info());
            let mut st = lock(&ctx.status);
            let opened = st.opened + 1;
            ctx.kept.store(display.is_some(), Ordering::Release);
            *st = PlayerStatus {
                state: PlayerState::Opening,
                name,
                opened,
                display,
                ..PlayerStatus::default()
            };
        }
        // every event from here to the next Opening is about this file; the status names it
        // already
        let _ = ctx.events.send(PlayerEvent::Opening);
        log!("opening {}", path.display());
        let demux = match ctx.backend.open(path) {
            Ok(d) => d,
            Err(e) => {
                let msg = format!("can't open {}: {e}", path.display());
                log!("{msg}");
                if ctx.kept.load(Ordering::Acquire) {
                    restore_ui(ctx);
                }
                set_state(ctx, PlayerState::Failed(msg.clone()));
                let _ = ctx
                    .events
                    .send(PlayerEvent::Failed(e.failure(FailureKind::NotMedia, msg)));
                return None;
            }
        };
        let mut info = demux.info().clone();
        info.chapters = chapters::normalise(info.chapters.to_vec()).into();
        let mut externals = external_subtitles(path, &mut info);
        let kept = kept_subtitles(
            ctx.backend.kept_subtitles(),
            path,
            &mut info,
            &mut externals,
        );
        let sh = Arc::new(Shared {
            bell: ctx.bell.clone(),
            stop: AtomicBool::new(false),
            generation: AtomicU64::new(0),
            tl: Mutex::new(Timeline {
                priming: true,
                ..Timeline::default()
            }),
            video_q: Queue::new(VIDEO_PACKETS),
            audio_q: Queue::new(AUDIO_PACKETS),
            frames: Queue::new(ctx.settings.frame_queue.max(1)),
            seek_req: Mutex::new(None),
            failure: Mutex::new(None),
            corrupt: AtomicU64::new(0),
            decode_errors: AtomicU64::new(0),
            late_drops: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            status: ctx.status.clone(),
            events: ctx.events.clone(),
            has_audio: AtomicBool::new(false),
            audio_drop: AtomicBool::new(false),
            start_us: info.start_us,
            cues: Arc::new(Cues::default()),
            sub_req: Mutex::new(None),
            sub_new: Mutex::new(Vec::new()),
            audio_req: Mutex::new(None),
            audio_stop: AtomicBool::new(false),
            audio_release: AtomicBool::new(false),
            played_at_us: AtomicI64::new(0),
            output_set: AtomicBool::new(false),
            subs_waiting: AtomicBool::new(false),
            grid: Mutex::new(None),
            anchor: Mutex::new(None),
        });
        let frame_us = info.video.as_ref().map_or(41_708, |v| v.rate.frame_us());
        let mut s = Session {
            sh,
            threads: Vec::new(),
            info,
            frame_us,
            subtitles: Selection::Off,
            forced: None,
            subtitles_chosen: false,
            last_seek: None,
            step_without: ctx.settings.step_without_chapters.as_secs_f64(),
            externals,
            kept,
            audio_params: Vec::new(),
            audio: None,
            eld: None,
            text_ready: false,
            text_q: None,
            followed: false,
        };
        match s.start(ctx, demux) {
            Ok(()) => Some(s),
            Err(e) => {
                let msg = e.to_string();
                log!("can't play: {msg}");
                s.finish(ctx, false);
                set_state(ctx, PlayerState::Failed(msg.clone()));
                let _ = ctx
                    .events
                    .send(PlayerEvent::Failed(e.failure(FailureKind::Internal, msg)));
                None
            }
        }
    }

    fn spawn(
        &mut self,
        name: &'static str,
        f: impl FnOnce() + Send + 'static,
    ) -> Result<(), MediaError> {
        let t = thread::Builder::new()
            .name(name.into())
            .spawn(f)
            .map_err(|e| {
                MediaError::of(
                    FailureKind::Internal,
                    e.raw_os_error(),
                    format!("can't start the {name} thread: {e}"),
                )
            })?;
        self.threads.push((name, t));
        Ok(())
    }

    fn failure(&self) -> Option<Failure> {
        lock(&self.sh.failure).clone()
    }

    /// The text thread with the renderer `r`, for the rest of the file: its queue.
    fn start_text(
        &mut self,
        ctx: &Ctx<B>,
        r: Box<dyn TextRenderer>,
        video: (u32, u32),
        sar: (u32, u32),
    ) -> Result<TextFeed, MediaError> {
        let (feed, rx) = text::channel();
        let setup = TextSetup {
            display: ctx.display.clone(),
            cues: self.sh.cues.clone(),
            video,
            sar,
            frame_us: self.frame_us,
        };
        let queue = rx.clone();
        self.spawn("text", move || {
            let stats = text::text_thread(rx, r, setup);
            if stats.renders > 0 {
                log!("text subtitles: {}", stats.describe());
            }
        })?;
        self.text_q = Some(queue);
        self.text_ready = true;
        Ok(feed)
    }

    /// After a seek or a chapter step: its picture is there, unless the seek failed (the
    /// failure ends the file instead).
    fn start(&mut self, ctx: &Ctx<B>, mut demux: B::Demuxer) -> Result<(), MediaError> {
        let s = &ctx.settings;
        let info = self.info.clone();
        log!(
            "{}: {} s, start {}, {} audio stream(s)",
            info.format,
            info.duration_us / 1_000_000,
            ms(info.start_us),
            info.audio.len()
        );
        let video = info.video.clone().ok_or_else(|| {
            MediaError::of(FailureKind::NoVideo, None, "the file has no video stream")
        })?;
        log!(
            "video #{}: {} {}x{} {}/{} fps, {} bit, {:?}{}{}",
            video.index,
            video.codec,
            video.width,
            video.height,
            video.rate.num,
            video.rate.den,
            video.bit_depth,
            video.dynamic,
            if video.mastering.is_some() {
                ", mastering display in the container"
            } else {
                ""
            },
            video
                .dovi
                .map(|d| format!(
                    ", Dolby Vision profile {}.{} (played as its base layer)",
                    d / 100,
                    d % 100
                ))
                .unwrap_or_default()
        );
        if !video.rate.is_known() {
            log!("the file gives no frame rate; assuming 24000/1001 for the schedule");
        }
        for a in &info.audio {
            log!("audio {a}");
        }
        if !info.chapters.is_empty() {
            log!(
                "{} chapter(s){}",
                info.chapters.len(),
                if chapters::usable(&info.chapters) {
                    ""
                } else {
                    ": too few to move between, Up and Down seek 60 s"
                }
            );
        }

        // the sink's ELD, read before choosing (it is valid while the TV is on): it gates
        // passthrough (with TERN_ELD_CHECK) and lays out decoded audio (always)
        let eld = match ctx.backend.eld(s) {
            Ok(bytes) => match Eld::parse(&bytes) {
                Ok(e) => {
                    log!(
                        "ELD of {:?}: {}; speakers 0x{:02x}",
                        e.monitor_name,
                        e.sads
                            .iter()
                            .map(|s| s.to_string())
                            .collect::<Vec<_>>()
                            .join(", "),
                        e.speakers
                    );
                    Some(e)
                }
                Err(err) => {
                    log!(
                        "the ELD doesn't parse ({err:?}); passthrough is not checked against the sink, decoded audio goes out as stereo"
                    );
                    None
                }
            },
            Err(e) => {
                log!(
                    "no ELD ({e}); passthrough is not checked against the sink, decoded audio goes out as stereo"
                );
                None
            }
        };
        let choice = audio::choose_audio(&info.audio, s, eld.as_ref());
        // the note: for a decoded track why it wasn't passed through; for a passed one, the
        // DTS core's reason or the other tracks'
        let note = |what: &str| {
            if choice.info.note.is_empty() {
                String::new()
            } else {
                format!(" ({what}{})", choice.info.note)
            }
        };
        match (&choice.stream, &choice.wire, &choice.pcm) {
            (Some(i), Some(w), _) => log!(
                "audio: #{i} passes through as {w}: {}{}",
                choice.reason,
                note("")
            ),
            (Some(i), None, Some(p)) => log!(
                "audio: #{i} is decoded to {p}: {}{}; the layout: {}",
                choice.reason,
                note("not passed through: "),
                p.why
            ),
            _ => log!(
                "audio: none, the video plays silent: {} ({})",
                choice.reason,
                choice.info.note
            ),
        }
        demux.select(Some(video.index), choice.stream);

        // subtitles: the mode's choice in the chosen audio's language
        for t in &info.subtitles {
            log!(
                "subtitles {}{}",
                t.describe(),
                if t.decodable { "" } else { " (no decoder)" }
            );
        }
        let audio_language = choice
            .stream
            .and_then(|i| info.audio.iter().find(|a| a.index == i))
            .map(|a| a.language.clone())
            .unwrap_or_default();
        // the text renderer, lent for the file when it has text subtitles
        let renderer = info
            .subtitles
            .iter()
            .any(|t| t.decodable && !t.bitmap())
            .then(|| ctx.backend.text_renderer())
            .flatten();
        let text_ready = renderer.is_some();
        let sub_choice = subtitle::choose_subtitle(
            &info.subtitles,
            s.subtitle_mode,
            &s.subtitle_languages,
            &audio_language,
            text_ready,
        );
        self.forced = subtitle::forced_track(&info.subtitles, &audio_language, text_ready).0;
        self.subtitles = sub_choice.selection;
        if !info.subtitles.is_empty() {
            log!("subtitles: {}", sub_choice.reason);
        }
        let video_size = (video.width, video.height);
        let feed = match renderer {
            Some(r) => Some(self.start_text(ctx, r, video_size, video.sar)?),
            None => None,
        };
        let mut subs = SubCtl::<B> {
            backend: ctx.backend.clone(),
            display: ctx.display.clone(),
            video: video.dynamic,
            video_size,
            aspect: tern_core::subtitle::TextLayout::new(video_size, video.sar, (1920, 1080))
                .aspect(),
            streams: info.subtitles.clone(),
            externals: self.externals.clone(),
            stage: None,
            ext: None,
            ext_text: false,
            loaded: None,
            text: feed,
            fonts: None,
            generation: 0,
        };
        let sub_failed = self
            .subtitles
            .track()
            .is_some_and(|t| !subs.change(&mut demux, &self.sh.cues, Some(t), info.start_us));
        let vparams = demux.params(video.index).ok_or_else(|| {
            MediaError::of(
                FailureKind::NoVideo,
                None,
                "no codec parameters for the video",
            )
        })?;
        let aparams = choice.stream.and_then(|i| demux.params(i));
        self.audio_params = info
            .audio
            .iter()
            .filter_map(|a| demux.params(a.index).map(|p| (a.index, Arc::new(p))))
            .collect();
        self.audio = choice.stream;
        self.eld = eld.clone();
        {
            let mut st = lock(&ctx.status);
            st.duration = Duration::from_micros(info.duration_us.max(0) as u64);
            st.video = Some(VideoInfo {
                codec: video.codec.clone(),
                width: video.width,
                height: video.height,
                frame_rate: (video.rate.num, video.rate.den),
                bit_depth: video.bit_depth,
                dynamic: video.dynamic,
                hardware: true,
                decoder: String::new(),
                decoding: None,
                dolby_vision: video.dovi.map(|d| {
                    let byte = |n: u32| u8::try_from(n).unwrap_or(u8::MAX);
                    (byte(d / 100), byte(d % 100))
                }),
                colour: video.colour,
                assumed_colour: tern_core::colour::ColourTags::assumed(
                    video.width,
                    video.height,
                    video.bit_depth,
                    video.dynamic != Dynamic::Sdr,
                ),
            });
            st.audio = Some(choice.info.clone());
            st.audio_tracks = info.audio.len();
            st.audio_list = audio::tracks(&info.audio, s, eld.as_ref()).into();
            st.subtitle_list = info.subtitles.as_slice().into();
            st.subtitle = Some(SubtitleInfo {
                selection: self.subtitles,
                failed: sub_failed.then_some(SubtitleFailure::Opening),
                by_request: false,
            });
            if !info.subtitles.is_empty() {
                st.subtitles = self.subtitles.label(&info.subtitles);
                if sub_failed {
                    st.subtitles.push_str(" (can't be decoded)");
                }
            }
            st.chapters = info.chapters.clone();
            st.step_without_chapters = s.step_without_chapters;
        }

        // demux and decode start; the first frame decides the rest
        let decoder = ctx
            .backend
            .decoder(&vparams, s)
            .map_err(|e| e.or_kind(FailureKind::Decoder))?;
        log!("decoder: {}", decoder.describe());
        if let Some(v) = lock(&ctx.status).video.as_mut() {
            v.hardware = !decoder.software();
            v.decoder = decoder.label();
            v.decoding = Some(decoder.decoding());
        }
        let (sh, aidx) = (self.sh.clone(), choice.stream);
        self.spawn("demux", move || {
            demux_thread(sh, demux, video.index, aidx, subs)
        })?;
        let (sh, backend, settings, display, frame_us) = (
            self.sh.clone(),
            ctx.backend.clone(),
            ctx.settings.clone(),
            ctx.display.clone(),
            self.frame_us,
        );
        self.spawn("decode", move || {
            decode_thread(sh, backend, vparams, decoder, settings, display, frame_us)
        })?;
        let (first_pts, first) = self.first_frame(Duration::from_secs(10))?;
        log!("first frame at {}", ms(first_pts));
        let mut video = video;
        if first.deinterlaced {
            // a frame per field: the mode and the schedule take the field rate
            let rate = soft::field_rate(video.rate);
            log!(
                "interlaced: deinterlaced to a frame per field, {}/{} fps",
                rate.num,
                rate.den
            );
            video.rate = rate;
            self.frame_us = rate.frame_us();
        } else if first.interlaced {
            log!("interlaced: shown woven (deinterlacing off, or not available)");
        }

        // HDR and the mode
        let mastering = video.mastering.or(first.mastering);
        let light = video.light.or(first.light);
        let edid = ctx.display.sink_edid();
        // the settings' HDR10 and HLG switches: off, that content goes out as SDR
        let allowed = match video.dynamic {
            Dynamic::Hdr10 => s.hdr10_output,
            Dynamic::Hlg => s.hlg_output,
            Dynamic::Sdr => true,
        };
        let (dynamic, why) = choose::output_dynamic(
            video.dynamic,
            if allowed { s.hdr } else { HdrPolicy::Off },
            ctx.display.has_hdr_property(),
            edid.as_ref(),
        );
        if let Some(why) = why {
            log!("output {dynamic:?} for {:?} video: {why}", video.dynamic);
        }
        let sdr_why = why.and_then(|w| w.sdr_reason());
        let hdr = HdrMetadata::new(dynamic, mastering.as_ref(), light.as_ref());
        if let Some(h) = &hdr {
            log!(
                "HDR metadata: {:?}, primaries {:?} white {:?}, mastering {}..{} cd/m², MaxCLL {} MaxFALL {}{}",
                h.eotf,
                h.primaries,
                h.white_point,
                f64::from(h.min_mastering_luminance) / 10000.0,
                h.max_mastering_luminance,
                h.max_cll,
                h.max_fall,
                if mastering.is_none() {
                    " (no mastering data in the file)"
                } else {
                    ""
                }
            );
        }
        // the modes and the UI mode as one hot-plug left them
        let (modes, ui) = ctx.display.mode_list();
        let before = ctx.display.output();
        // the mode a file stays in when the refresh rate isn't adjusted is the UI's, with the
        // last file's output still there too
        let stay = match modes.get(ui) {
            Some(ui) if ctx.display.output_held() => ui.clone(),
            _ => before.mode.clone(),
        };
        let (mode, kind) = pick_mode(&modes, ui, &stay, &video, s);
        let hdr_out = dynamic != Dynamic::Sdr;
        let req = OutputRequest {
            mode: mode.clone(),
            dynamic,
            hdr,
            max_bpc: if hdr_out || video.bit_depth > 8 {
                s.hdr_max_bpc
            } else {
                s.sdr_max_bpc
            },
            colorspace: if hdr_out {
                s.hdr_colorspace.clone()
            } else {
                s.sdr_colorspace.clone()
            },
        };
        let (asked, asked_dynamic) = (OutputMode::of(&req.mode), req.dynamic);
        // the stream's colour, for a UI's video tap (the output's may differ: HDR refused)
        ctx.display.set_video_colour(Some(VideoColour {
            tags: video.colour.or(tern_core::colour::ColourTags::assumed(
                video.width,
                video.height,
                video.bit_depth,
                video.dynamic != Dynamic::Sdr,
            )),
            hdr: HdrMetadata::new(video.dynamic, mastering.as_ref(), light.as_ref()),
        }));
        let out = set_output(ctx, req, first.frame)?;
        self.sh.output_set.store(true, Ordering::Release);
        self.sh.cues.set_ready(true);
        self.sh.update(|t| t.start_us = Some(first_pts));
        let changed = !same_output(&before, &out);
        let mut dinfo: DisplayInfo = ctx.display.info();
        dinfo.mode_match = match_name(kind, s.mode_switch);
        let hdr_video = video.dynamic != Dynamic::Sdr;
        let output_info = OutputInfo {
            mode: OutputMode::of(&out.mode),
            asked,
            matched: kind,
            adjusting: s.mode_switch,
            dynamic: out.dynamic,
            asked_dynamic,
            max_bpc: out.max_bpc,
            colorimetry: out.colorspace.clone(),
            metadata: out.hdr,
            sdr: match (hdr_video, out.dynamic, dynamic) {
                (true, Dynamic::Sdr, Dynamic::Sdr) => sdr_why,
                // asked for HDR, refused: the fallback to SDR
                (true, Dynamic::Sdr, Dynamic::Hdr10 | Dynamic::Hlg) => Some(SdrReason::Refused),
                (false, _, _) | (true, Dynamic::Hdr10 | Dynamic::Hlg, _) => None,
            },
        };
        {
            let mut st = lock(&ctx.status);
            st.display = Some(dinfo);
            st.output = Some(output_info);
            ctx.kept.store(false, Ordering::Release);
        }
        if changed {
            let _ = ctx.events.send(PlayerEvent::ModeChanged);
            if !s.settle.is_zero() {
                log!("waiting {} ms for the TV to settle", s.settle.as_millis());
                let end = Instant::now() + s.settle;
                while Instant::now() < end && self.failure().is_none() {
                    thread::sleep(Duration::from_millis(20));
                }
            }
        }

        // audio, opened after the modeset (the HDMI audio clock is set up when the PCM is)
        let output = match (choice.wire, choice.pcm) {
            (Some(w), _) => Some(Output::Pass(w)),
            (None, Some(p)) => Some(Output::Pcm(p)),
            _ => None,
        };
        if let (Some(p), Some(output)) = (aparams, output) {
            self.start_audio(ctx, &p, &output)?;
        }

        // the subtitles read so far are made for this output before the first refresh
        let end = Instant::now() + Duration::from_millis(500);
        while self.sh.subs_waiting.load(Ordering::Acquire) && Instant::now() < end {
            thread::sleep(Duration::from_millis(2));
        }

        // the presenter, then go
        let refresh_us = out.mode.period_us();
        let mut cfg = SchedulerConfig::new(self.frame_us, refresh_us, kind.cadence());
        cfg.window = s.sync_window.max(1);
        cfg.threshold_us = self.frame_us * i64::from(s.sync_threshold_pct) / 100;
        log!(
            "schedule: frame {} on refresh {} ({}), correct past {} (the other way past {} more) averaged over {} frames, jump past {}",
            ms(self.frame_us),
            ms(refresh_us),
            match_name(kind, s.mode_switch),
            ms(cfg.threshold_us),
            ms(cfg.hysteresis_us),
            cfg.window,
            ms(cfg.resync_us)
        );
        let (sh, display, trace) = (self.sh.clone(), ctx.display.clone(), s.trace_frames);
        let frame_us = self.frame_us;
        self.spawn("present", move || {
            present_thread(sh, display, cfg, frame_us, trace)
        })?;
        self.go(ctx);
        set_state(ctx, PlayerState::Playing);
        let _ = ctx.events.send(PlayerEvent::Started);
        Ok(())
    }

    /// Opens the sink for `output` and starts the audio thread on it; a sink that can't be
    /// opened leaves the file silent (said in the status).
    fn start_audio(
        &mut self,
        ctx: &Ctx<B>,
        p: &B::Params,
        output: &Output,
    ) -> Result<(), MediaError> {
        let s = &ctx.settings;
        match ctx.backend.sink(p, output, s) {
            Ok(sink) => {
                log!("audio sink: {}", sink.describe());
                if let Output::Pcm(_) = output {
                    // what opened (a refused layout falls back to stereo)
                    let mut st = lock(&ctx.status);
                    if let Some(a) = st.audio.as_mut() {
                        (a.wire_rate, a.wire_channels) = (sink.rate(), sink.channels());
                        let mix = sink.downmix();
                        a.downmix = mix.map(|d| d.to_string()).unwrap_or_default();
                        a.delivery = Some(AudioDelivery::Decoded {
                            rate: sink.rate(),
                            channels: sink.channels(),
                            downmix: mix,
                        });
                    }
                }
                self.sh.audio_drop.store(false, Ordering::Release);
                self.sh.has_audio.store(true, Ordering::Release);
                let (sh, display, offset, keep) = (
                    self.sh.clone(),
                    ctx.display.clone(),
                    s.audio_offset_us,
                    s.audio_keep_alive,
                );
                if keep.is_on() && sink.can_keep_alive() {
                    log!(
                        "audio keep-alive: {} a pause, through seeks; idle fill {}",
                        match keep.limit() {
                            Some(d) => format!("at most {} min in", d.as_secs() / 60),
                            None => "through".to_string(),
                        },
                        sink.idle_name()
                    );
                }
                self.spawn("audio", move || {
                    audio_thread(sh, sink, display, offset, keep)
                })?;
            }
            Err(e) => {
                log!("can't open the audio output ({e}); playing silent");
                self.sh.has_audio.store(false, Ordering::Release);
                self.sh.audio_drop.store(true, Ordering::Release);
                self.sh.audio_q.clear();
                let failure = e.failure(
                    FailureKind::AudioSink,
                    format!("can't open the audio output: {e}"),
                );
                {
                    let mut st = lock(&ctx.status);
                    if let Some(a) = st.audio.as_mut() {
                        a.passthrough = false;
                        (a.wire_rate, a.wire_channels, a.hbr) = (0, 0, false);
                        a.downmix.clear();
                        a.note = format!("the audio output failed: {e}");
                        a.failed = Some(failure.errno);
                    }
                }
                let _ = ctx
                    .events
                    .send(PlayerEvent::Fallback(failure, Fallback::Silent));
            }
        }
        Ok(())
    }

    /// Waits for the first frame of generation 0 and takes it off the queue.
    fn first_frame(&self, timeout: Duration) -> Result<(i64, Decoded), MediaError> {
        let end = Instant::now() + timeout;
        loop {
            if let Some(f) = self.failure() {
                return Err(f.into());
            }
            let got = self.sh.frames.with(|q| match q.front() {
                Some(FrameItem::Frame { generation: 0, .. }) => q.pop_front().map(Ok),
                Some(FrameItem::End { .. }) => Some(Err(())),
                _ => None,
            });
            match got {
                Some(Ok(FrameItem::Frame {
                    pts_us, decoded, ..
                })) => return Ok((pts_us, decoded)),
                Some(_) => {
                    // a file whose video has no picture to show: a broken file
                    return Err(MediaError::of(
                        FailureKind::NotMedia,
                        None,
                        "the video ended before its first frame",
                    ));
                }
                None => {}
            }
            if Instant::now() > end {
                return Err(MediaError::of(
                    FailureKind::Stalled,
                    None,
                    format!("no frame from the decoder within {} s", timeout.as_secs()),
                ));
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Ends the priming of the current generation: waits (a little) for the audio buffer,
    /// then lets the clock run.
    fn go(&self, ctx: &Ctx<B>) {
        let has_audio = self.sh.has_audio.load(Ordering::Acquire);
        if has_audio {
            let end = Instant::now() + Duration::from_millis(1500);
            while Instant::now() < end && !self.sh.tl().audio_ready && self.failure().is_none() {
                thread::sleep(Duration::from_millis(5));
            }
            if !self.sh.tl().audio_ready {
                log!("the audio buffer isn't full after 1.5 s; starting anyway");
            }
        }
        let now = ctx.display.now_us();
        let sh = &self.sh;
        sh.update(|t| {
            t.priming = false;
            if !has_audio || t.audio_ended {
                let start = t.start_us.unwrap_or(0);
                t.clock = if t.paused {
                    PlaybackClock::Paused { media_us: start }
                } else {
                    sh.on_grid(
                        t,
                        PlaybackClock::Free {
                            media_us: start,
                            mono_us: now,
                        },
                    )
                };
            }
        });
    }

    fn pause(&mut self, ctx: &Ctx<B>, on: bool) {
        let now = ctx.display.now_us();
        let audio_runs = self.sh.has_audio.load(Ordering::Acquire);
        let sh = &self.sh;
        sh.update(|t| {
            if t.paused == on {
                return;
            }
            t.paused = on;
            if !audio_runs || t.audio_ended {
                t.clock = if on {
                    t.clock.paused_at(now)
                } else {
                    sh.on_grid(t, t.clock.free_from(now))
                };
            }
        });
        if !on {
            self.sh.played_at_us.store(now, Ordering::Release);
        }
        log!("{}", if on { "pause" } else { "play" });
        set_state(
            ctx,
            if on {
                PlayerState::Paused
            } else {
                PlayerState::Playing
            },
        );
    }

    /// The subtitle key: the next of off, forced only and each stream (each file beside the
    /// media last), shown at once (module comment of `subs`).
    fn cycle_subtitles(&mut self, ctx: &Ctx<B>) {
        if self.info.subtitles.is_empty() {
            return;
        }
        let next = subtitle::cycle(&self.info.subtitles, self.subtitles, self.forced);
        log!(
            "subtitles: {} -> {}",
            self.subtitles.label(&self.info.subtitles),
            next.label(&self.info.subtitles)
        );
        self.subtitles_chosen = true;
        self.show_subtitles(ctx, next);
    }

    /// Shows `next`, as asked: with a seek back to the picture when it needs one.
    fn show_subtitles(&mut self, ctx: &Ctx<B>, next: Selection) {
        if self.change_subtitles(ctx, next, true) {
            let pos = self.position(ctx);
            log!(
                "subtitles: back to {} so the new track shows at once",
                ms(pos)
            );
            self.seek_to(ctx, pos, pos, None);
        }
    }

    /// Shows the subtitle stream `index`, all of it (a command): refused when the file has
    /// none such or it can't be decoded.
    fn select_subtitles(&mut self, ctx: &Ctx<B>, index: usize) -> Result<TrackKind, TrackRefusal> {
        let Some(t) = self.info.subtitles.iter().find(|t| t.index == index) else {
            return Err(TrackRefusal::NoSuchTrack);
        };
        if !t.decodable {
            return Err(TrackRefusal::NotPlayable);
        }
        let next = Selection::Stream(index);
        log!(
            "subtitles: {} -> {} (asked for)",
            self.subtitles.label(&self.info.subtitles),
            next.label(&self.info.subtitles)
        );
        self.subtitles_chosen = true;
        self.show_subtitles(ctx, next);
        Ok(TrackKind::Subtitles)
    }

    /// A subtitle got online for this film (a command, [`PlayerControl::add_subtitle`]):
    /// listed after the other tracks and shown. The file is read here, on the control thread:
    /// the threads that play wait for nothing, and one that can't be read changes nothing.
    /// It is in memory whole then, so no seek is needed for it to show at once.
    fn add_subtitle(&mut self, ctx: &Ctx<B>, path: &Path) -> Result<usize, TrackRefusal> {
        let name = path.file_name().and_then(|n| n.to_str());
        let Some(sub) = name.and_then(KeptSub::parse).filter(|_| {
            path.parent()
                .is_some_and(|p| Some(p) == self.kept.as_deref())
        }) else {
            log!(
                "subtitles: {} is not one kept for this film",
                name.unwrap_or_default()
            );
            return Err(TrackRefusal::NoSuchTrack);
        };
        let text = match ctx.backend.external_text(path, &sub.language) {
            Ok(t) if !t.events.is_empty() => t,
            Ok(_) => {
                log!("subtitles: nothing to show in {}", path.display());
                return Err(TrackRefusal::NotPlayable);
            }
            Err(e) => {
                log!("subtitles: {} can't be read: {e}", path.display());
                return Err(TrackRefusal::NotPlayable);
            }
        };
        // a film without text subtitles was lent no renderer when it opened
        let feed = if self.text_q.is_none() {
            let video = self.info.video.as_ref();
            let started = video
                .map(|v| ((v.width, v.height), v.sar))
                .zip(ctx.backend.text_renderer())
                .map(|((size, sar), r)| self.start_text(ctx, r, size, sar));
            match started {
                Some(Ok(f)) => Some(f),
                Some(Err(e)) => {
                    log!("{e}");
                    return Err(TrackRefusal::NotPlayable);
                }
                None => {
                    log!("subtitles: no text renderer");
                    return Err(TrackRefusal::NotPlayable);
                }
            }
        } else {
            None
        };
        let listed = self.externals.iter().find(|f| f.path == path);
        let index = match listed.map(|f| f.index) {
            Some(index) => {
                // read again: what shows of it now is the old file's
                if self.subtitles == Selection::Stream(index) {
                    self.subtitles = Selection::Off;
                }
                index
            }
            None => add_kept(
                &mut self.info,
                &mut self.externals,
                path.to_path_buf(),
                &sub,
            ),
        };
        let stream = self.info.subtitles.iter().find(|s| s.index == index);
        let file = self.externals.iter().find(|f| f.index == index);
        let (Some(stream), Some(file)) = (stream.cloned(), file.cloned()) else {
            return Err(TrackRefusal::NoSuchTrack);
        };
        log!(
            "subtitles: got online: {}, {} events",
            stream.describe(),
            text.events.len()
        );
        lock(&ctx.status).subtitle_list = self.info.subtitles.as_slice().into();
        lock(&self.sh.sub_new).push(Added {
            stream,
            file,
            text,
            feed,
        });
        self.subtitles_chosen = true;
        self.show_subtitles(ctx, Selection::Stream(index));
        Ok(index)
    }

    /// Subtitles by `mode`, chosen as when the file opened (a command); forced only follows
    /// the audio from then on, as at the start.
    fn set_subtitle_mode(&mut self, ctx: &Ctx<B>, mode: SubtitleMode) {
        let language = self
            .audio
            .and_then(|i| self.info.audio.iter().find(|a| a.index == i))
            .map(|a| a.language.clone())
            .unwrap_or_default();
        let choice = subtitle::choose_subtitle(
            &self.info.subtitles,
            mode,
            &ctx.settings.subtitle_languages,
            &language,
            self.text_ready,
        );
        log!("subtitles: {mode:?} asked for: {}", choice.reason);
        self.forced = subtitle::forced_track(&self.info.subtitles, &language, self.text_ready).0;
        self.subtitles_chosen = mode != SubtitleMode::ForcedOnly;
        self.show_subtitles(ctx, choice.selection);
    }

    /// Shows `next` from now on; true when a seek back to the picture is needed for it to show
    /// at once (a stream read from a file: its packets read ahead of the switch were not
    /// decoded). Off and a text file beside the media or got online (whole in memory) need none.
    fn change_subtitles(&mut self, ctx: &Ctx<B>, next: Selection, by_request: bool) -> bool {
        let old = self.subtitles.track();
        self.subtitles = next;
        // the label first: the demux thread may add "(can't be decoded)" to it
        {
            let mut st = lock(&ctx.status);
            st.subtitles = next.label(&self.info.subtitles);
            st.subtitle = Some(SubtitleInfo {
                selection: next,
                failed: None,
                by_request,
            });
        }
        if next.track() == old {
            return false;
        }
        // from the frame the presenter showed last, not the clock (up to a frame past it):
        // paused, that frame is the one to get its subtitle
        let at = self
            .sh
            .cues
            .position(self.sh.tl().generation)
            .unwrap_or_else(|| self.info.start_us + self.position(ctx));
        *lock(&self.sh.sub_req) = Some((next.track(), at));
        // the old picture goes at once, paused too (the presenter commits idle ones)
        if let Err(e) = ctx.display.show_subtitle(None) {
            log!("taking the subtitles off: {e}");
        }
        next.track().is_some_and(|t| {
            !self
                .externals
                .iter()
                .any(|f| f.index == t.index && f.sub.text())
        })
    }

    /// The audio key: the next audio stream that can play (file order), passed through or
    /// decoded as `choose_audio` would play it alone; the sink is opened again for it (a
    /// change between passthrough and PCM, or of rate, needs that anyway) and the picture
    /// goes back to where it was, so the new sound starts there. For this file only.
    fn cycle_audio(&mut self, ctx: &Ctx<B>) {
        let s = ctx.settings.clone();
        let eld = self.eld.clone();
        let plan = |a: &AudioStream| audio::choose_audio(std::slice::from_ref(a), &s, eld.as_ref());
        let playable: Vec<&AudioStream> = self
            .info
            .audio
            .iter()
            .filter(|a| plan(a).stream.is_some())
            .collect();
        let at = playable.iter().position(|a| Some(a.index) == self.audio);
        let next = match at {
            Some(i) => playable.get(i + 1).or(playable.first()),
            None => playable.first(),
        };
        let Some(next) = next.copied().filter(|n| Some(n.index) != self.audio) else {
            log!("the audio key: no other audio stream can play");
            return;
        };
        let next = next.clone();
        self.switch_audio(ctx, next);
    }

    /// Plays the audio stream `index` (a command), as the audio key would: refused when the
    /// file has none such or it can't play here.
    fn select_audio(&mut self, ctx: &Ctx<B>, index: usize) -> Result<TrackKind, TrackRefusal> {
        let Some(next) = self.info.audio.iter().find(|a| a.index == index).cloned() else {
            return Err(TrackRefusal::NoSuchTrack);
        };
        let alone = audio::choose_audio(
            std::slice::from_ref(&next),
            &ctx.settings,
            self.eld.as_ref(),
        );
        if alone.stream.is_none() {
            return Err(TrackRefusal::NotPlayable);
        }
        if Some(index) == self.audio {
            if let Some(a) = lock(&ctx.status).audio.as_mut() {
                a.by_request = true;
            }
            return Ok(TrackKind::Audio);
        }
        self.switch_audio(ctx, next);
        Ok(TrackKind::Audio)
    }

    /// Plays `next` from where the picture is: the sink opened again for it.
    fn switch_audio(&mut self, ctx: &Ctx<B>, next: AudioStream) {
        let s = ctx.settings.clone();
        let choice = audio::choose_audio(std::slice::from_ref(&next), &s, self.eld.as_ref());
        let output = match (&choice.wire, &choice.pcm) {
            (Some(w), _) => Output::Pass(*w),
            (None, Some(p)) => Output::Pcm(p.clone()),
            _ => return,
        };
        let pos = self.position(ctx);
        log!(
            "audio: #{} -> {next}, {}: {}",
            self.audio.map_or("none".to_string(), |i| i.to_string()),
            match &output {
                Output::Pass(w) => format!("passed through as {w}"),
                Output::Pcm(p) => format!("decoded to {p}"),
            },
            choice.reason
        );
        // the old sound stops and its device closes before the new one opens
        self.sh.audio_stop.store(true, Ordering::Release);
        if let Some(i) = self.threads.iter().position(|(n, _)| *n == "audio") {
            let (_, t) = self.threads.remove(i);
            if t.join().is_err() {
                log!("the audio thread panicked");
            }
        }
        self.sh.audio_stop.store(false, Ordering::Release);
        self.sh.has_audio.store(false, Ordering::Release);
        self.sh.audio_drop.store(true, Ordering::Release);
        self.sh.audio_q.clear();
        {
            let mut st = lock(&ctx.status);
            let mut info = choice.info.clone();
            info.by_request = true;
            st.audio = Some(info);
        }
        self.audio = Some(next.index);
        *lock(&self.sh.audio_req) = Some(Some(next.index));
        // forced subtitles follow the sound's language, unless the subtitle key chose
        if !self.subtitles_chosen && matches!(self.subtitles, Selection::Forced(_)) {
            let forced =
                subtitle::forced_track(&self.info.subtitles, &next.language, self.text_ready).0;
            if forced != self.forced {
                self.forced = forced;
                self.change_subtitles(ctx, Selection::Forced(forced), false);
            }
        }
        // the new sink opens between the seek's halves: while it opens (ALSA takes a while)
        // the demuxer drops audio packets (`audio_drop`), so it may read the new stream only
        // once the sink takes them. The new audio thread starts in the new generation and
        // drops what the demuxer still queues of the old stream meanwhile.
        let t0 = Instant::now();
        let (generation, target) = self.announce_seek(pos, pos);
        let params = self
            .audio_params
            .iter()
            .find(|(i, _)| *i == next.index)
            .map(|(_, p)| p.clone());
        match params {
            Some(p) => {
                if let Err(e) = self.start_audio(ctx, &p, &output) {
                    log!("{e}");
                }
            }
            None => log!("audio #{}: no codec parameters; silent", next.index),
        }
        self.publish_seek(generation, target);
        self.last_seek = Some(t0);
        self.wait_seek(ctx, t0, None);
    }

    /// The position now, from the file's start, in µs.
    fn position(&self, ctx: &Ctx<B>) -> i64 {
        let now = ctx.display.now_us();
        let tl = self.sh.tl();
        tl.clock
            .position_at(now)
            .or(tl.start_us)
            .unwrap_or(self.info.start_us)
            - self.info.start_us
    }

    /// A seek or chapter step (`first`), with the ones queued behind it folded in: each
    /// counts from the target of the one before, and one seek goes to the last target. A
    /// seek starts at most every [`SEEK_SPACING`]; the steps that come meanwhile fold in too.
    /// Each command gets its `Seeking`, and its `Seeked` once the seek is done; a stop, an
    /// open or the end coming after them gives the seek up (the file ends instead).
    fn moves(
        &mut self,
        ctx: &Ctx<B>,
        first: Command,
        rx: &Receiver<Command>,
        pending: &mut VecDeque<Command>,
    ) {
        let pos = self.position(ctx);
        let (mut to, mut moved, mut asked) = (pos, false, 0u32);
        let ready = self.last_seek.map(|t| t + SEEK_SPACING);
        let mut next = Some(first);
        loop {
            if let Some(c) = next.take() {
                let _ = ctx.events.send(PlayerEvent::Seeking);
                asked += 1;
                if let Some(t) = self.target_of(&c, to) {
                    (to, moved) = (t, true);
                }
            }
            take_waiting(rx, pending);
            match pending.front() {
                Some(Command::Seek(..) | Command::Chapter(_)) => {
                    next = pending.pop_front();
                    continue;
                }
                Some(_) => break,
                None => {}
            }
            let wait = ready.and_then(|r| r.checked_duration_since(Instant::now()));
            match wait {
                Some(w) if moved => match rx.recv_timeout(w) {
                    Ok(Command::Wake) => {}
                    Ok(c) => pending.push_back(c),
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => pending.push_back(Command::Quit),
                },
                _ => break,
            }
        }
        if asked > 1 {
            log!("{asked} seeks or chapter steps in a row: one seek, to the last one's target");
        }
        if pending.front().is_some_and(ends_session) {
            log!("the seek is given up: the file ends after it");
            return;
        }
        if moved && !self.seek_to(ctx, to, pos, Some((rx, pending))) {
            return;
        }
        if self.failure().is_none() {
            for _ in 0..asked {
                let _ = ctx.events.send(PlayerEvent::Seeked);
            }
        }
    }

    /// Where a seek or chapter step goes from `at` (µs from the file's start, as far as a
    /// seek goes), or `None` when it stays.
    fn target_of(&self, c: &Command, at: i64) -> Option<i64> {
        let clamp = |to: i64| {
            let to = if self.info.duration_us > 0 {
                to.min(self.last_seek_us())
            } else {
                to
            };
            to.max(0)
        };
        let by = |secs: f64, relative: bool| {
            let to = (secs * 1_000_000.0) as i64;
            clamp(if relative { to.saturating_add(at) } else { to })
        };
        let step = match c {
            Command::Seek(secs, relative) => return Some(by(*secs, *relative)),
            Command::Chapter(step) => *step,
            _ => return None,
        };
        // to the start of the next chapter, or of the current or previous one; by the
        // setting's step in a file without chapters
        let micros = |d: Duration| i64::try_from(d.as_micros()).unwrap_or(i64::MAX);
        let from = Duration::from_micros(at.max(0) as u64);
        let last = (self.info.duration_us > 0)
            .then(|| Duration::from_micros(self.last_seek_us().max(0) as u64));
        match chapters::step(&self.info.chapters, from, step, last) {
            ChapterJump::To { chapter, position } => {
                match chapter {
                    Some(i) => log!(
                        "chapter {:?}: to chapter {}/{} at {}",
                        step,
                        i + 1,
                        self.info.chapters.len(),
                        ms(micros(position))
                    ),
                    None => log!("chapter {step:?}: to the start, before the first chapter"),
                }
                Some(clamp(micros(position)))
            }
            ChapterJump::Stay => {
                log!(
                    "chapter {step:?}: in the last chapter, or the next starts in the file's last second"
                );
                None
            }
            // with less than a step left, on stays, as in the last chapter: going to the
            // last second would end the file
            ChapterJump::NoChapters => match step {
                ChapterStep::Previous => Some(by(-self.step_without, true)),
                ChapterStep::Next => {
                    let to = at.saturating_add((self.step_without * 1_000_000.0) as i64);
                    if self.info.duration_us > 0 && to > self.last_seek_us() {
                        log!("chapter {step:?}: less than a step is left of the file");
                        None
                    } else {
                        Some(clamp(to))
                    }
                }
            },
        }
    }

    /// The latest position a seek goes to, in µs from the file's start: a second before its
    /// end, so a frame is left to show. Meaningful when the duration is known.
    fn last_seek_us(&self) -> i64 {
        self.info.duration_us.saturating_sub(1_000_000)
    }

    /// To `to` µs from the file's start (from `pos`, for the log); `false` when it was given
    /// up for a command that ends the file (`commands`: the channel and what was taken off it,
    /// which a seek waiting for its frame watches).
    fn seek_to(
        &mut self,
        ctx: &Ctx<B>,
        to: i64,
        pos: i64,
        commands: Option<(&Receiver<Command>, &mut VecDeque<Command>)>,
    ) -> bool {
        let t0 = Instant::now();
        self.last_seek = Some(t0);
        self.request_seek(to, pos);
        self.wait_seek(ctx, t0, commands)
    }

    /// Starts a seek to `to` µs from the file's start: a new generation, the queues emptied,
    /// the demux thread asked.
    fn request_seek(&mut self, to: i64, pos: i64) {
        let (generation, target) = self.announce_seek(to, pos);
        self.publish_seek(generation, target);
    }

    /// A seek's first half: the new generation in the counter and the timeline, then the
    /// queues emptied. Only the demux thread makes packets of a generation, and only once
    /// [`Session::publish_seek`] asked it; the decoder makes its frames from those packets. So
    /// nothing of the new generation exists yet and the emptying drops only older items;
    /// older ones the threads still queue after it are dropped by whoever takes them (each
    /// drops what is older than its own generation and leaves what is newer).
    fn announce_seek(&mut self, mut to: i64, pos: i64) -> (u64, i64) {
        if self.info.duration_us > 0 {
            to = to.min(self.last_seek_us());
        }
        let to = to.max(0);
        let target = self.info.start_us + to;
        let generation = self.sh.generation.fetch_add(1, Ordering::AcqRel) + 1;
        log!(
            "seek to {} (from {}), generation {generation}",
            ms(to),
            ms(pos)
        );
        self.sh.update(|t| {
            *t = Timeline {
                generation,
                priming: true,
                target_us: Some(target),
                paused: t.paused,
                ..Timeline::default()
            }
        });
        self.sh.video_q.clear();
        self.sh.audio_q.clear();
        self.sh.frames.clear();
        (generation, target)
    }

    /// A seek's second half: the demux thread is asked; packets and frames of the new
    /// generation are queued from here on.
    fn publish_seek(&self, generation: u64, target: i64) {
        *lock(&self.sh.seek_req) = Some((generation, target));
    }

    /// Waits for the seek's first frame, then lets the clock run; `false` when a stop or
    /// another file came first (the file ends: nothing waits on a decoder that may never
    /// answer) or the seek failed the file.
    fn wait_seek(
        &mut self,
        ctx: &Ctx<B>,
        t0: Instant,
        mut commands: Option<(&Receiver<Command>, &mut VecDeque<Command>)>,
    ) -> bool {
        let end = t0 + SEEK_PATIENCE;
        while self.sh.tl().start_us.is_none() {
            if let Some((rx, pending)) = commands.as_mut() {
                take_waiting(rx, pending);
                if pending.iter().any(ends_session) {
                    log!(
                        "seek given up after {} ms: the file ends",
                        t0.elapsed().as_millis()
                    );
                    return false;
                }
            }
            if self.failure().is_some() {
                return false;
            }
            if Instant::now() > end {
                self.sh.fail(Failure::new(
                    FailureKind::Stalled,
                    None,
                    format!("no frame within {} s of a seek", SEEK_PATIENCE.as_secs()),
                ));
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
        self.go(ctx);
        log!("seek done in {} ms", t0.elapsed().as_millis());
        true
    }

    /// `Some` once the session is over: `Ok` at the end of the file, `Err` on a failure.
    fn outcome(&self) -> Option<Result<(), Failure>> {
        if let Some(f) = self.failure() {
            return Some(Err(f));
        }
        let t = self.sh.tl();
        let audio_done = !self.sh.has_audio.load(Ordering::Acquire) || t.audio_ended;
        (t.video_ended && audio_done).then_some(Ok(()))
    }

    /// Stops and joins the threads, then puts the screen back as the UI had it; with `keep`,
    /// another file may follow, and the output stays as it is, the video plane off
    /// (`Display::hold_output`), if this one ended well: no failure, every thread joined.
    /// Either way this file's frames and framebuffers are released when it returns, before
    /// the next decoder asks for its own (4K fits in CMA once).
    ///
    /// A thread still running after [`JOIN_PATIENCE`] (stuck in FFmpeg or a driver) is left
    /// behind and named in what this returns: the screen comes back all the same and the next
    /// file can open, though what the thread holds (a decoder's buffers) stays held.
    fn finish(mut self, ctx: &Ctx<B>, keep: bool) -> Vec<&'static str> {
        self.sh.stop.store(true, Ordering::Release);
        if let Some(q) = &self.text_q {
            q.close();
        }
        self.sh.video_q.close();
        self.sh.audio_q.close();
        self.sh.frames.close();
        // queued frames go first: with a fixed pool, a decoder waiting for a free buffer
        // inside FFmpeg only returns once frames are released
        self.sh.frames.clear();
        // the presenter first (it drives the display), then audio (closes the PCM before the
        // modeset back), then the decoder and the demuxer
        let order = ["present", "audio", DECODE, "demux", "text"];
        let end = Instant::now() + JOIN_PATIENCE;
        let mut left = Vec::new();
        for name in order {
            if let Some(pos) = self.threads.iter().position(|(n, _)| *n == name) {
                let (_, t) = self.threads.remove(pos);
                while !t.is_finished() && Instant::now() < end {
                    self.sh.frames.clear();
                    thread::sleep(Duration::from_millis(2));
                }
                if t.is_finished() {
                    if t.join().is_err() {
                        log!("the {name} thread panicked");
                    }
                } else {
                    // dropping the handle detaches the thread; it holds its own references
                    // the decoder holds its device and CMA until the program ends; the
                    // others end on their own once their call returns (a demuxer in a slow
                    // read of a share holds only the read-only file)
                    log!(
                        "the {name} thread didn't stop within {} s: left behind ({})",
                        JOIN_PATIENCE.as_secs(),
                        if name == DECODE {
                            "the decoder stays held until tern-shell restarts"
                        } else {
                            "it ends by itself when its call returns"
                        }
                    );
                    left.push(name);
                }
            }
            self.sh.frames.clear();
        }
        self.sh.frames.clear();
        self.sh.video_q.clear();
        self.sh.audio_q.clear();
        ctx.display.set_driven(false);
        let kept = keep && left.is_empty() && self.failure().is_none() && {
            let held = ctx.display.hold_output();
            match &held {
                Ok(()) => log!("the output stays for the next file, the video plane off"),
                Err(e) => log!("can't keep the output for the next file: {e}"),
            }
            held.is_ok()
        };
        if kept {
            // under the status's lock: a reader sees the display as it was, or as kept
            let _st = lock(&ctx.status);
            ctx.kept.store(true, Ordering::Release);
        } else {
            restore_ui(ctx);
        }
        if left.contains(&DECODE) {
            // before the event that ends the file, whichever it is: the core restarts the
            // program for it
            let _ = ctx.events.send(PlayerEvent::LeftBehind);
        }
        left
    }
}

/// How the mode matches the video, for the overlay: "off" when the refresh rate isn't
/// adjusted and the mode stayed.
fn match_name(kind: ModeMatch, switching: bool) -> String {
    let stayed = matches!(
        kind,
        ModeMatch::Exact | ModeMatch::Multiple(_) | ModeMatch::None
    );
    if !switching && stayed {
        "off".into()
    } else {
        kind.to_string()
    }
}

fn pick_mode(
    modes: &[ModeTiming],
    ui: usize,
    now: &ModeTiming,
    video: &VideoStream,
    s: &Settings,
) -> (ModeTiming, ModeMatch) {
    let policy = ModePolicy {
        tolerance_ppm: s.mode_tolerance_ppm,
        max_multiple: s.mode_max_multiple.max(1),
        allow_other_size: s.mode_other_size,
        match_resolution: s.match_resolution,
        excluded: s.modes_off.clone(),
    };
    let size = (video.width, video.height);
    if !s.mode_switch || modes.is_empty() {
        // the refresh rate stays the screen's; "Match resolution" may still take the video's
        // size at that rate (mode::choose_size_only)
        let Some(here) = modes.iter().position(|m| m == now) else {
            let kind = if mode::refresh_matches(now, video.rate, 1, policy.tolerance_ppm) {
                ModeMatch::Exact
            } else {
                ModeMatch::None
            };
            log!(
                "refresh rate not adjusted (the settings, or TERN_MODE_SWITCH=0): staying in {}",
                now
            );
            return (now.clone(), kind);
        };
        let c = mode::choose_size_only(modes, here, video.rate, size, &policy);
        let m = modes.get(c.index).cloned().unwrap_or_else(|| now.clone());
        if c.index == here {
            log!(
                "refresh rate not adjusted (the settings, or TERN_MODE_SWITCH=0): staying in {} ({}){}",
                now,
                c.kind,
                if s.match_resolution {
                    "; no mode of the video's size at this rate"
                } else {
                    ""
                }
            );
        } else {
            log!(
                "refresh rate not adjusted (the settings, or TERN_MODE_SWITCH=0), resolution matched: {}x{} in {m} ({})",
                video.width,
                video.height,
                c.kind
            );
        }
        return (m, c.kind);
    }
    let c = mode::choose_mode(modes, ui, video.rate, size, &policy);
    let m = modes
        .get(c.index)
        .or_else(|| modes.get(ui))
        .cloned()
        .unwrap_or_else(|| now.clone());
    log!(
        "mode for {}x{} at {}/{} fps: {} ({}); the UI mode is {}",
        video.width,
        video.height,
        video.rate.num,
        video.rate.den,
        m,
        c.kind,
        modes.get(ui).map(|m| m.to_string()).unwrap_or_default()
    );
    (m, c.kind)
}

fn same_output(a: &OutputState, b: &OutputState) -> bool {
    a.mode == b.mode
        && a.dynamic == b.dynamic
        && a.hdr == b.hdr
        && a.colorspace == b.colorspace
        && a.max_bpc == b.max_bpc
}

/// The modeset, with fallbacks: the same mode in SDR, then the UI mode in SDR (the
/// display's as it is now: a hot-plug may have brought another sink since the mode was
/// chosen).
fn set_output<B: Backend>(
    ctx: &Ctx<B>,
    req: OutputRequest,
    first: Box<dyn tern_display::PrimeFrame>,
) -> Result<OutputState, MediaError> {
    let err = match ctx.display.set_output(&req, Some(first)) {
        Ok(o) => return Ok(o),
        Err(e) => e,
    };
    log!("the modeset was refused ({err}); trying fallbacks");
    let s = &ctx.settings;
    let mut tries = Vec::new();
    if req.dynamic != Dynamic::Sdr {
        tries.push((
            Fallback::Sdr,
            OutputRequest {
                dynamic: Dynamic::Sdr,
                hdr: None,
                max_bpc: s.sdr_max_bpc,
                colorspace: s.sdr_colorspace.clone(),
                ..req.clone()
            },
        ));
    }
    let (modes, ui) = ctx.display.mode_list();
    if let Some(ui) = modes.get(ui) {
        tries.push((
            Fallback::UiMode,
            OutputRequest {
                mode: ui.clone(),
                dynamic: Dynamic::Sdr,
                hdr: None,
                max_bpc: s.sdr_max_bpc,
                colorspace: s.sdr_colorspace.clone(),
            },
        ));
    }
    let refused = Failure::new(
        FailureKind::ModeRefused,
        display_errno(&err),
        format!("the modeset was refused: {err}"),
    );
    let mut last: DisplayError = err;
    for (fallback, t) in tries {
        match ctx.display.set_output(&t, None) {
            Ok(o) => {
                log!("fallback taken: {} {:?}", t.mode, t.dynamic);
                let _ = ctx.events.send(PlayerEvent::Fallback(refused, fallback));
                return Ok(o);
            }
            Err(e) => {
                log!("fallback {} {:?} refused: {e}", t.mode, t.dynamic);
                last = e;
            }
        }
    }
    Err(MediaError::of(
        FailureKind::ModeRefused,
        display_errno(&last),
        format!("no modeset works: {last}"),
    ))
}

/// The system's error number behind a display error, when there is one.
fn display_errno(e: &DisplayError) -> Option<i32> {
    match e {
        DisplayError::Io(_, e) | DisplayError::Rejected(_, e) => e.raw_os_error(),
        DisplayError::NoConnector { .. }
        | DisplayError::NoCrtc
        | DisplayError::NoPlane(_)
        | DisplayError::Busy
        | DisplayError::NoHdrProperty
        | DisplayError::Unsupported(_) => None,
    }
}

/// A subtitle file that is not a stream of the media file, and its track's index.
#[derive(Clone)]
struct SubFile {
    index: usize,
    path: PathBuf,
    /// The `.sub` of a VobSub pair (`path` is its `.idx`).
    pictures: Option<PathBuf>,
    sub: ExternalSub,
}

/// A subtitle got online while the file plays ([`Session::add_subtitle`]), read already.
struct Added {
    stream: SubtitleStream,
    file: SubFile,
    text: ExternalText,
    /// The text thread started for it.
    feed: Option<TextFeed>,
}

/// The index the next track gets: after every stream of the file and every track listed.
fn next_index(info: &MediaInfo) -> usize {
    info.subtitles
        .iter()
        .map(|t| t.index)
        .chain(info.audio.iter().map(|a| a.index))
        .chain(info.video.iter().map(|v| v.index))
        .max()
        .map_or(0, |m| m + 1)
}

/// The subtitles got online for the film `path` before, from its folder under `dir`
/// (`tern_core::kept`), listed after the others: that folder.
fn kept_subtitles(
    dir: &Path,
    path: &Path,
    info: &mut MediaInfo,
    files: &mut Vec<SubFile>,
) -> Option<PathBuf> {
    let folder = match readonly::metadata(path) {
        Ok(m) => kept::film_folder(dir, &m),
        Err(e) => {
            log!("subtitles got online: can't look at the film: {e}");
            return None;
        }
    };
    match kept::list(&folder) {
        Ok(subs) => {
            for (path, sub) in subs {
                add_kept(info, files, path, &sub);
            }
        }
        Err(e) => log!("subtitles got online: can't list {}: {e}", folder.display()),
    }
    Some(folder)
}

/// Lists the subtitle `sub` got online, kept at `path`, after the other tracks: its index.
fn add_kept(info: &mut MediaInfo, files: &mut Vec<SubFile>, path: PathBuf, sub: &KeptSub) -> usize {
    let index = next_index(info);
    let x = ExternalSub {
        file: sub.file_name(),
        codec: "subrip",
        language: sub.language.clone(),
        title: sub.release.clone(),
        forced: sub.kind == KeptKind::Forced,
        hearing_impaired: sub.kind == KeptKind::Sdh,
        ..ExternalSub::default()
    };
    info.subtitles.push(SubtitleStream {
        index,
        name: x.codec.to_string(),
        decodable: true,
        language: x.language.clone(),
        title: x.title.clone(),
        default: false,
        forced: x.forced,
        hearing_impaired: x.hearing_impaired,
        external: true,
        online: true,
    });
    files.push(SubFile {
        index,
        path,
        pictures: None,
        sub: x,
    });
    index
}

/// Lists the subtitle files beside `path` ([`beside::subtitles`]) after the file's own
/// tracks.
fn external_subtitles(path: &Path, info: &mut MediaInfo) -> Vec<SubFile> {
    let mut out = Vec::new();
    for (next, file) in (next_index(info)..).zip(beside::subtitles(path)) {
        let x = &file.sub;
        info.subtitles.push(SubtitleStream {
            index: next,
            name: x.codec.to_string(),
            decodable: true,
            language: x.language.clone(),
            title: x.title.clone(),
            default: x.default,
            forced: x.forced,
            hearing_impaired: x.hearing_impaired,
            external: true,
            online: false,
        });
        out.push(SubFile {
            index: next,
            path: file.path,
            pictures: file.pictures,
            sub: file.sub,
        });
    }
    out
}

/// What the demux thread needs for subtitles: the source shown now (a stream of the file, a
/// `.sup` beside it read along, or a text file beside it whole in memory) and the text
/// thread's queue.
struct SubCtl<B: Backend> {
    backend: Arc<B>,
    display: Arc<Display>,
    video: Dynamic,
    video_size: (u32, u32),
    /// The picture's display aspect (Tern's style for plain text is laid out for it).
    aspect: f64,
    streams: Vec<SubtitleStream>,
    externals: Vec<SubFile>,
    /// The decoder of the stream shown (the file's, or the `.sup`'s).
    stage: Option<Stage<B::SubDecoder>>,
    /// Pictures beside the media (a `.sup`, a VobSub pair): their demuxer, their stream, a
    /// packet read ahead of the file's, and whether it ended.
    ext: Option<ExtSource<B>>,
    /// A text file beside the media shows (its events are all with the text thread).
    ext_text: bool,
    /// The events of the subtitle got online just now, by its track, until it shows.
    loaded: Option<(usize, ExternalText)>,
    text: Option<TextFeed>,
    /// The file's fonts, read at the first ASS stream.
    fonts: Option<Vec<FontFile>>,
    /// The player's generation the demux thread reads for.
    generation: u64,
}

struct ExtSource<B: Backend> {
    demux: B::Demuxer,
    stream: usize,
    held: Option<(PacketMeta, B::Packet)>,
    ended: bool,
}

impl<B: Backend> SubCtl<B> {
    fn stream(&self, index: usize) -> Option<&SubtitleStream> {
        self.streams.iter().find(|s| s.index == index)
    }

    /// Subtitles got online since the last look.
    fn take_added(&mut self, added: Vec<Added>) {
        for a in added {
            let index = a.stream.index;
            if self.stream(index).is_none() {
                self.streams.push(a.stream);
                self.externals.push(a.file);
            }
            self.loaded = Some((index, a.text));
            self.text = a.feed.or(self.text.take());
        }
    }

    /// A change of track from the control thread, at `at_us` (file time); false when the
    /// track can't be shown (none shown).
    fn change(
        &mut self,
        demux: &mut B::Demuxer,
        cues: &Cues,
        to: Option<SubtitleTrack>,
        at_us: i64,
    ) -> bool {
        let epoch = cues.clear();
        let was_text = self.ext_text || self.stage.as_ref().is_some_and(|s| s.text_stream);
        let same = self.ext.is_none()
            && !self.ext_text
            && self.stage.as_ref().map(|s| s.index) == to.map(|t| t.index);
        if let (Some(t), Some(stage), true) = (to, self.stage.as_mut(), same) {
            stage.forced_only = t.forced_only;
            stage.flush(epoch, self.generation, at_us);
            return true;
        }
        self.ext = None;
        self.ext_text = false;
        self.stage = None;
        demux.select_subtitle(None);
        if was_text && let Some(f) = &self.text {
            f.send(TextMsg::Off);
        }
        let Some(t) = to else {
            return true;
        };
        let Some(stream) = self.stream(t.index).cloned() else {
            return false;
        };
        let shown = if stream.external {
            self.open_external(t, &stream, epoch, at_us)
        } else {
            self.open_stream(demux, t, &stream, epoch, at_us)
        };
        if !shown && let Some(f) = &self.text {
            f.send(TextMsg::Off);
        }
        shown
    }

    /// The text thread's track for a text stream: its own header for ASS (with the file's
    /// fonts), Tern's for the rest.
    fn text_track(&mut self, codec: &str, header: String, demux: Option<&mut B::Demuxer>) {
        let Some(feed) = self.text.clone() else {
            return;
        };
        let styled = subtitle::styled_codec(codec) && !header.trim().is_empty();
        let fonts = if styled {
            match (&self.fonts, demux) {
                (Some(f), _) => f.clone(),
                (None, Some(d)) => {
                    let f = d.fonts();
                    if !f.is_empty() {
                        log!(
                            "subtitles: {} font(s) from the file, {} kB",
                            f.len(),
                            f.iter().map(|x| x.data.len()).sum::<usize>() >> 10
                        );
                    }
                    self.fonts = Some(f.clone());
                    f
                }
                (None, None) => Vec::new(),
            }
        } else {
            Vec::new()
        };
        feed.send(TextMsg::Track {
            header: if styled {
                header
            } else {
                subtitle::plain_header(self.aspect)
            },
            styled,
            fonts,
        });
    }

    fn open_stream(
        &mut self,
        demux: &mut B::Demuxer,
        t: SubtitleTrack,
        stream: &SubtitleStream,
        epoch: u64,
        at_us: i64,
    ) -> bool {
        let made = demux
            .params(t.index)
            .ok_or_else(|| MediaError::new("no codec parameters"))
            .and_then(|p| self.backend.subtitle_decoder(&p));
        let decoder = match made {
            Ok(d) => d,
            Err(e) => {
                log!("subtitles #{}: no decoder ({e}); none shown", t.index);
                return false;
            }
        };
        demux.select_subtitle(Some(t.index));
        let mut stage = Stage::new(
            t.index,
            t.forced_only,
            decoder,
            self.video,
            self.video_size,
            self.text.clone(),
            epoch,
        );
        stage.text_stream = !stream.bitmap();
        if !stream.bitmap() {
            self.text_track(&stream.name, stage.header(), Some(demux));
            if let Some(f) = &self.text {
                f.send(TextMsg::Reset {
                    epoch,
                    generation: self.generation,
                    at_us,
                    keep: false,
                });
            }
        }
        self.stage = Some(stage);
        true
    }

    /// A file beside the media: text read whole and handed to the text thread; pictures (a
    /// `.sup`, a VobSub pair) opened and read along with the file.
    fn open_external(
        &mut self,
        t: SubtitleTrack,
        stream: &SubtitleStream,
        epoch: u64,
        at_us: i64,
    ) -> bool {
        let file = self.externals.iter().find(|f| f.index == stream.index);
        let Some(SubFile {
            path,
            pictures,
            sub: x,
            ..
        }) = file.cloned()
        else {
            return false;
        };
        if x.text() {
            if self.text.is_none() {
                log!("subtitles: {}: text, and no text renderer", x.file);
                return false;
            }
            let loaded = self.loaded.take().filter(|(i, _)| *i == stream.index);
            let got = match loaded {
                Some((_, text)) => text,
                None => {
                    let t0 = Instant::now();
                    let got = match self.backend.external_text(&path, &x.language) {
                        Ok(g) => g,
                        Err(e) => {
                            log!("subtitles: {} can't be read: {e}", x.file);
                            return false;
                        }
                    };
                    log!(
                        "subtitles: {} read in {} ms: {} events, {}",
                        x.file,
                        t0.elapsed().as_millis(),
                        got.events.len(),
                        got.charset
                    );
                    got
                }
            };
            self.text_track(stream.name.as_str(), got.header, None);
            if let Some(f) = &self.text {
                f.send(TextMsg::Reset {
                    epoch,
                    generation: self.generation,
                    at_us,
                    keep: true,
                });
                // one message: never dropped (TextFeed::send)
                f.send(TextMsg::Events(got.events));
            }
            self.ext_text = true;
            return true;
        }
        let opened = match &pictures {
            Some(sub) => self.backend.open_vobsub(&path, sub, x.stream),
            None => self.backend.open(&path),
        };
        let opened = opened.and_then(|mut d| {
            let inner = d
                .info()
                .subtitles
                .first()
                .map(|s| s.index)
                .ok_or_else(|| MediaError::new("no subtitle stream in it"))?;
            let p = d
                .params(inner)
                .ok_or_else(|| MediaError::new("no codec parameters"))?;
            let dec = self.backend.subtitle_decoder(&p)?;
            d.select(None, None);
            d.select_subtitle(Some(inner));
            if at_us > 0 {
                d.seek(at_us)?;
            }
            Ok((d, inner, dec))
        });
        match opened {
            Ok((d, inner, dec)) => {
                log!("subtitles: {} opened", x.file);
                self.stage = Some(Stage::new(
                    stream.index,
                    t.forced_only,
                    dec,
                    self.video,
                    self.video_size,
                    None,
                    epoch,
                ));
                self.ext = Some(ExtSource {
                    demux: d,
                    stream: inner,
                    held: None,
                    ended: false,
                });
                true
            }
            Err(e) => {
                log!("subtitles: {} can't be opened: {e}", x.file);
                false
            }
        }
    }

    /// A seek to `at_us` for `generation`: the list emptied, every source from there.
    fn seek(&mut self, cues: &Cues, generation: u64, at_us: i64) {
        self.generation = generation;
        let epoch = cues.seek(generation);
        if let Some(stage) = self.stage.as_mut() {
            stage.flush(epoch, generation, at_us);
        }
        if let Some(ext) = self.ext.as_mut() {
            ext.held = None;
            ext.ended = false;
            if let Err(e) = ext.demux.seek(at_us) {
                log!("subtitles: the file beside the media can't seek: {e}");
            }
        }
        if self.ext_text
            && let Some(f) = &self.text
        {
            f.send(TextMsg::Reset {
                epoch,
                generation,
                at_us,
                keep: true,
            });
        }
    }

    /// The pictures beside the media read up to `until` (file time): its packets decoded as
    /// the file's own would be.
    fn read_along(&mut self, until: i64, cues: &Cues, ready: bool) {
        let display = self.display.clone();
        let (Some(ext), Some(stage)) = (self.ext.as_mut(), self.stage.as_mut()) else {
            return;
        };
        for _ in 0..64 {
            if ext.ended {
                return;
            }
            let next = match ext.held.take() {
                Some(h) => Some(h),
                None => match ext.demux.read() {
                    Ok(Some(p)) => Some(p),
                    Ok(None) => None,
                    Err(e) => {
                        log!("subtitles: the file beside the media: {e}; no more read");
                        None
                    }
                },
            };
            let Some((meta, pkt)) = next else {
                ext.ended = true;
                return;
            };
            if meta.stream != ext.stream {
                continue;
            }
            if meta.pts_us.is_some_and(|p| p > until) {
                ext.held = Some((meta, pkt));
                return;
            }
            stage.packet(meta, pkt, &display, cues, ready);
        }
    }
}

fn demux_thread<B: Backend>(
    sh: Arc<Shared<B::Packet>>,
    mut demux: B::Demuxer,
    video: usize,
    mut audio: Option<usize>,
    mut subs: SubCtl<B>,
) {
    let mut generation = 0u64;
    let mut at_end = false;
    let mut errors = 0u32;
    let (mut vpkts, mut apkts, mut spkts) = (0u64, 0u64, 0u64);
    while !sh.stopped() {
        sub_tick(&sh, &mut subs, &mut demux);
        let req = lock(&sh.seek_req).take();
        if let Some((g, target)) = req {
            if let Some(a) = lock(&sh.audio_req).take() {
                demux.select(Some(video), a);
                audio = a;
            }
            match demux.seek(target) {
                Ok(()) => log!("demuxer at {} for generation {g}", ms(target - sh.start_us)),
                Err(e) => log!("the seek failed ({e}); reading on from where the demuxer is"),
            }
            sh.cues.set_horizon(i64::MIN);
            subs.seek(&sh.cues, g, target);
            generation = g;
            at_end = false;
        }
        // a seek announced and not asked yet (the control thread opens the new audio sink
        // in between): what the demuxer would read now is stale
        if sh.generation.load(Ordering::Acquire) > generation {
            sh.sleep(Duration::from_millis(2));
            continue;
        }
        if at_end {
            sh.sleep(Duration::from_millis(20));
            continue;
        }
        let read = demux.read();
        // a demuxer left behind in a slow read comes back here, perhaps into the next
        // file's time: nothing of it goes on
        if sh.stopped() {
            break;
        }
        match read {
            Ok(Some((meta, pkt))) => {
                errors = 0;
                if let Some(p) = meta.pts_us {
                    sh.cues.read_up_to(p);
                    // pictures beside the media are read a second ahead of the file
                    if subs.ext.is_some() {
                        let ready = sh.output_set.load(Ordering::Acquire);
                        subs.read_along(p.saturating_add(1_000_000), &sh.cues, ready);
                    }
                }
                let q = if meta.stream == video {
                    vpkts += 1;
                    &sh.video_q
                } else if Some(meta.stream) == audio {
                    apkts += 1;
                    // no sink, or it failed: nobody reads this queue
                    if sh.audio_drop.load(Ordering::Acquire) {
                        continue;
                    }
                    &sh.audio_q
                } else {
                    if subs.ext.is_none()
                        && let Some(stage) = subs.stage.as_mut()
                        && stage.index == meta.stream
                    {
                        spkts += 1;
                        let ready = sh.output_set.load(Ordering::Acquire);
                        stage.packet(meta, pkt, &subs.display, &sh.cues, ready);
                        sh.subs_waiting
                            .store(stage.waiting() > 0, Ordering::Release);
                    }
                    continue;
                };
                push_packet(
                    &sh,
                    &mut || sub_tick(&sh, &mut subs, &mut demux),
                    q,
                    Item::Packet {
                        generation,
                        meta,
                        pkt,
                    },
                );
            }
            Ok(None) => {
                sh.cues.set_horizon(i64::MAX);
                if subs.ext.is_some() {
                    let ready = sh.output_set.load(Ordering::Acquire);
                    subs.read_along(i64::MAX, &sh.cues, ready);
                }
                log!(
                    "end of file: {vpkts} video, {apkts} audio and {spkts} subtitle packets in generation {generation}{}",
                    subs.stage
                        .as_ref()
                        .map(|s| format!(", {} subtitle pictures", s.pictures))
                        .unwrap_or_default()
                );
                push_packet(
                    &sh,
                    &mut || sub_tick(&sh, &mut subs, &mut demux),
                    &sh.video_q,
                    Item::End { generation },
                );
                if audio.is_some() && !sh.audio_drop.load(Ordering::Acquire) {
                    push_packet(
                        &sh,
                        &mut || sub_tick(&sh, &mut subs, &mut demux),
                        &sh.audio_q,
                        Item::End { generation },
                    );
                }
                at_end = true;
            }
            Err(e) => {
                errors += 1;
                log!("read error {errors}: {e}");
                if errors >= 50 {
                    sh.fail(e.failure(
                        FailureKind::Unreadable,
                        format!("the file can't be read: {e}"),
                    ));
                    break;
                }
            }
        }
    }
}

/// The subtitles' part of the demux thread, also while it waits for room in a queue (paused):
/// a change of track the control thread asked for, then the packets that waited for the
/// output.
fn sub_tick<B: Backend>(sh: &Shared<B::Packet>, subs: &mut SubCtl<B>, demux: &mut B::Demuxer) {
    let change = lock(&sh.sub_req).take();
    // after it: a subtitle got online was put there before the change that names it
    let added = std::mem::take(&mut *lock(&sh.sub_new));
    if !added.is_empty() {
        subs.take_added(added);
    }
    if let Some((to, at)) = change
        && !subs.change(demux, &sh.cues, to, at)
        && let Some(t) = to
    {
        {
            let mut st = lock(&sh.status);
            if !st.subtitles.ends_with(")") {
                st.subtitles.push_str(" (can't be shown)");
            }
            if let Some(s) = st.subtitle.as_mut() {
                s.failed.get_or_insert(SubtitleFailure::Change);
            }
        }
        let _ = sh.events.send(PlayerEvent::Changed);
        log!("subtitles #{}: can't be shown", t.index);
    }
    sh.cues.release();
    catch_up_subs(sh, subs);
}

/// Decodes the subtitle packets that waited for the file's output, once it is set.
fn catch_up_subs<B: Backend>(sh: &Shared<B::Packet>, subs: &mut SubCtl<B>) {
    if let Some(stage) = subs.stage.as_mut()
        && sh.output_set.load(Ordering::Acquire)
    {
        stage.decode_waiting(&subs.display, &sh.cues);
    }
    sh.subs_waiting.store(
        subs.stage.as_ref().is_some_and(|s| s.waiting() > 0),
        Ordering::Release,
    );
}

/// Waits for room, giving up when the session stops or a seek is announced (the packet is
/// stale); `idle` runs while it waits (the subtitles' catch-up).
fn push_packet<P>(sh: &Shared<P>, idle: &mut dyn FnMut(), q: &Queue<Item<P>>, mut item: Item<P>) {
    let audio = std::ptr::eq(q, &sh.audio_q);
    loop {
        if sh.stopped()
            || sh.generation.load(Ordering::Acquire) > item.generation()
            || lock(&sh.seek_req).is_some()
        {
            return;
        }
        if audio && sh.audio_drop.load(Ordering::Acquire) {
            return;
        }
        // a seek's clear may come while this waits for room: the generation it raised first
        // is read again under the queue's lock, so a stale packet never lands after it
        let generation = item.generation();
        match q.push_while(item, STEP, || {
            sh.generation.load(Ordering::Acquire) <= generation
        }) {
            Ok(()) => return,
            Err(back) => item = back,
        }
        idle();
    }
}

fn push_frame<P>(sh: &Shared<P>, generation: u64, mut item: FrameItem) {
    loop {
        // a seek made it stale
        if sh.stopped() || sh.generation.load(Ordering::Acquire) > generation {
            return;
        }
        match sh.frames.push_while(item, STEP, || {
            sh.generation.load(Ordering::Acquire) <= generation
        }) {
            Ok(()) => return,
            Err(back) => item = back,
        }
    }
}

#[derive(Default)]
struct DecodeState {
    generation: u64,
    target: Option<i64>,
    last_pts: Option<i64>,
    skipped: u64,
    frames: u64,
    errors_in_a_row: u32,
    /// "Out of frame memory" errors in a row ([`NOMEM_REOPEN`]), and the reopens for them
    /// since the last picture.
    nomem: u32,
    nomem_reopens: u32,
    /// Pictures are held back: after an out-of-memory error until the next key frame comes
    /// (its time then in `hold_from`); after a reopen for it no packet goes in before a key.
    holding: bool,
    wait_key: bool,
    hold_from: Option<i64>,
    held: u64,
}

/// The decoder thread's pace: time spent in the decoder per frame, the catch-up of a
/// software decoder that falls behind, and what the status says about the decoder.
struct Pace<'a> {
    display: &'a Display,
    gov: Governor,
    times: DecodeTimes,
    /// Time in decoder calls since the last frame came out.
    busy_us: u64,
    /// The decoder's label as the status has it, and whether frames come deinterlaced.
    label: String,
    deinterlaced: bool,
    /// The late frames said in the log since `logged`.
    unlogged_drops: u64,
    logged: Option<Instant>,
}

impl Pace<'_> {
    fn busy(&mut self, since: Instant) {
        self.busy_us += since.elapsed().as_micros() as u64;
    }
}

/// Decoder errors in a row that end the session (one damaged packet doesn't).
const DECODE_ERRORS: u32 = 30;
/// "Out of frame memory" errors in a row before the decoder is closed and opened anew.
const NOMEM_REOPEN: u32 = 8;

/// The SoC's temperature, for the line at the end of a file (`None` off the Pi).
fn cpu_temperature() -> Option<f64> {
    let t = std::fs::read_to_string("/sys/class/thermal/thermal_zone0/temp").ok()?;
    t.trim().parse::<f64>().ok().map(|m| m / 1000.0)
}

fn decode_thread<B: Backend>(
    sh: Arc<Shared<B::Packet>>,
    backend: Arc<B>,
    params: B::Params,
    decoder: B::Decoder,
    settings: Arc<Settings>,
    display: Arc<Display>,
    frame_us: i64,
) {
    let mut dec = Some(decoder);
    let mut st = DecodeState::default();
    let mut pace = Pace {
        display: &display,
        gov: Governor::default(),
        times: DecodeTimes::default(),
        busy_us: 0,
        label: dec.as_ref().map(|d| d.label()).unwrap_or_default(),
        deinterlaced: false,
        unlogged_drops: 0,
        logged: None,
    };
    'items: while !sh.stopped() {
        let item = match sh.video_q.pop(STEP) {
            Pop::Item(i) => i,
            Pop::Empty => continue,
            Pop::Closed => break,
        };
        let g = item.generation();
        if g < sh.generation.load(Ordering::Acquire) {
            continue;
        }
        if g != st.generation {
            let t0 = Instant::now();
            st = DecodeState {
                generation: g,
                target: sh.tl().target_us,
                ..DecodeState::default()
            };
            let level = pace.gov.reset();
            // a software decoder flushes (its scanout buffers stay imported); the hardware
            // one is opened anew unless TERN_SEEK=flush
            let software = dec.as_ref().is_some_and(|d| d.software());
            if settings.seek == SeekMode::Flush || software {
                if let Some(d) = dec.as_mut() {
                    d.flush();
                    if let Some(l) = level {
                        d.catch_up(l);
                    }
                }
                log!("decoder flushed for generation {g}");
            } else {
                drop(dec.take());
                // the old decoder's close may have taken long (stuck in FFmpeg, then let go):
                // a file that ended meanwhile is no longer this thread's to touch
                if sh.stopped() {
                    break;
                }
                display.forget_buffers();
                match backend.decoder(&params, &settings) {
                    Ok(d) => {
                        log!(
                            "decoder reopened for generation {g} in {} ms",
                            t0.elapsed().as_millis()
                        );
                        dec = Some(d);
                    }
                    Err(e) => {
                        sh.fail(e.failure(
                            FailureKind::Decoder,
                            format!("can't reopen the decoder: {e}"),
                        ));
                        break;
                    }
                }
            }
        }
        // the item's packet, sent again when the decoder didn't take it
        'packet: loop {
            if sh.stopped() {
                break 'items;
            }
            let Some(d) = dec.as_mut() else {
                break 'items;
            };
            let (pkt, key) = match &item {
                Item::Packet { pkt, meta, .. } => (Some(pkt), meta.key.then_some(meta.pts_us)),
                Item::End { .. } => (None, None),
            };
            if st.holding {
                match key {
                    // its picture and those after it show; what came out before it doesn't
                    Some(pts) => {
                        (st.holding, st.wait_key, st.hold_from) = (false, false, pts.or(Some(0)));
                    }
                    // a decoder reopened for memory starts at a key frame
                    None if st.wait_key && pkt.is_some() => break 'packet,
                    None => {}
                }
            }
            let (e, taken) = match feed(&sh, d, pkt, &mut st, &settings, frame_us, &mut pace) {
                Ok(()) => break 'packet,
                Err(v) => v,
            };
            let n = sh.decode_errors.fetch_add(1, Ordering::Relaxed) + 1;
            if pkt.is_some() && e.errno == Some(libc::ENOMEM) {
                // out of frame memory (CMA): the decoder goes on, its pictures damaged until
                // the next key frame, so they are held back until then. A packet it took is
                // gone; one it didn't (the error came out of receive while it was full) goes
                // in again, so a key frame that would end the hold isn't lost. When it goes on
                // failing, a new decoder once (the old one's queued frames released first),
                // then the file fails
                st.nomem += 1;
                if !st.holding {
                    log!(
                        "decode error {n}: the decoder is out of frame memory ({e}); pictures held back until the next key frame"
                    );
                }
                (st.holding, st.hold_from) = (true, None);
                if st.nomem < NOMEM_REOPEN {
                    if taken {
                        break 'packet;
                    }
                    continue 'packet;
                }
                if st.nomem_reopens > 0 {
                    sh.fail(Failure::new(
                        FailureKind::Decoder,
                        Some(libc::ENOMEM),
                        format!(
                            "the video decoder ran out of frame memory {} times in a row, also after a new one",
                            st.nomem
                        ),
                    ));
                    break 'items;
                }
                drop(dec.take());
                // the file may have ended while the old decoder closed: nothing more to do
                if sh.stopped() {
                    break 'items;
                }
                sh.frames.clear();
                display.forget_buffers();
                match backend.decoder(&params, &settings) {
                    Ok(d) => {
                        log!(
                            "decoder reopened after {} out-of-memory errors in a row; it starts at the next key frame",
                            st.nomem
                        );
                        dec = Some(d);
                        (st.nomem, st.nomem_reopens, st.wait_key) = (0, 1, true);
                    }
                    Err(e) => {
                        sh.fail(Failure::new(
                            FailureKind::Decoder,
                            e.errno.or(Some(libc::ENOMEM)),
                            format!(
                                "the video decoder ran out of frame memory and can't reopen: {e}"
                            ),
                        ));
                        break 'items;
                    }
                }
                // a key frame goes to the new decoder; anything else waits for one
                continue 'packet;
            }
            if pkt.is_none() {
                // the stream is over whatever the decoder says: the video ends here
                log!(
                    "decode error {n} while draining at the end: {e}; the video ends after {} frames",
                    st.frames
                );
                let generation = st.generation;
                push_frame(&sh, generation, FrameItem::End { generation });
                break 'packet;
            }
            st.errors_in_a_row += 1;
            log!(
                "decode error {n} ({} in a row): {e}; skipping the packet",
                st.errors_in_a_row
            );
            if st.errors_in_a_row >= DECODE_ERRORS {
                sh.fail(Failure::new(
                    FailureKind::Decoder,
                    e.errno,
                    format!("decoding failed {} times in a row: {e}", st.errors_in_a_row),
                ));
                break 'items;
            }
            break 'packet;
        }
    }
    // the file's line: how long a frame took, so the journal shows the headroom
    let out_us = if pace.deinterlaced {
        frame_us / 2
    } else {
        frame_us
    };
    let g = &pace.gov;
    let stats = dec.as_ref().map(|d| d.stats()).unwrap_or_default();
    log!(
        "decode times ({}, copy included): {}{}{}{}",
        pace.label,
        pace.times.summary(out_us),
        if g.dropped + g.skipped + g.shown_late > 0 {
            format!(
                "; {} dropped late, {} shown late (the picture kept moving), {} not decoded while catching up (levels reached: loop filter {}, non-reference {}, key frames {})",
                g.dropped, g.shown_late, g.skipped, g.raised[1], g.raised[2], g.raised[3]
            )
        } else {
            String::new()
        },
        if stats.is_empty() {
            String::new()
        } else {
            format!("; {stats}")
        },
        cpu_temperature()
            .map(|t| format!("; CPU {t:.1} °C"))
            .unwrap_or_default()
    );
}

fn feed<P, D: VideoDecoder<Packet = P>>(
    sh: &Shared<P>,
    dec: &mut D,
    pkt: Option<&P>,
    st: &mut DecodeState,
    s: &Settings,
    frame_us: i64,
    pace: &mut Pace<'_>,
) -> Result<(), (MediaError, bool)> {
    let mut stuck = 0;
    loop {
        let t = Instant::now();
        let sent = dec.send(pkt);
        pace.busy(t);
        // an error from send: the packet is taken (and gone); from receive: taken if the
        // send before said so
        let accepted = sent.map_err(|e| (e, true))?;
        let (got, eof) = drain(sh, dec, st, s, frame_us, pace).map_err(|e| (e, accepted))?;
        if pkt.is_none() {
            if eof || !accepted {
                log!(
                    "decoder drained: {} frames in generation {}",
                    st.frames,
                    st.generation
                );
                push_frame(
                    sh,
                    st.generation,
                    FrameItem::End {
                        generation: st.generation,
                    },
                );
                return Ok(());
            }
            continue;
        }
        if accepted {
            return Ok(());
        }
        if got == 0 {
            stuck += 1;
            if stuck > 2000 {
                return Err((
                    MediaError::new("the decoder takes no packet and gives no frame"),
                    true,
                ));
            }
            thread::sleep(Duration::from_millis(1));
        }
        if sh.stopped() {
            return Ok(());
        }
    }
}

/// Takes the frames the decoder has: (frames taken, end of stream reached).
fn drain<P, D: VideoDecoder<Packet = P>>(
    sh: &Shared<P>,
    dec: &mut D,
    st: &mut DecodeState,
    s: &Settings,
    frame_us: i64,
    pace: &mut Pace<'_>,
) -> Result<(usize, bool), MediaError> {
    let mut got = 0;
    loop {
        let t = Instant::now();
        let received = dec.receive();
        pace.busy(t);
        let d = match received? {
            Received::Again => return Ok((got, false)),
            Received::Eof => return Ok((got, true)),
            Received::Frame(d) => d,
        };
        pace.times.add(pace.busy_us);
        pace.busy_us = 0;
        // a thread left behind that came back: the file is over and the status is the next
        // file's; its frames go (dropped here)
        if sh.stopped() {
            return Ok((got, true));
        }
        got += 1;
        st.frames += 1;
        st.errors_in_a_row = 0;
        if st.frames == 1 {
            let desc = d.frame.desc();
            log!(
                "generation {}: first frame {}x{} {} {} {} objects {} planes {:?} {:?}, crop {},{}{}",
                st.generation,
                desc.width,
                desc.height,
                tern_display::formats::fourcc_name(desc.format),
                tern_display::formats::modifier_name(
                    desc.objects.first().map_or(0, |o| o.modifier)
                ),
                desc.objects.len(),
                desc.planes.len(),
                desc.encoding,
                desc.range,
                desc.crop_left,
                desc.crop_top,
                match (d.interlaced, d.deinterlaced) {
                    (_, true) => ", deinterlaced",
                    (true, false) => ", interlaced (woven)",
                    _ => "",
                }
            );
        }
        if st.frames == 1 || d.deinterlaced != pace.deinterlaced {
            // a hardware decoder that fell back to software, or a deinterlacer that started
            pace.deinterlaced = d.deinterlaced;
            let label = dec.label();
            if label != pace.label {
                log!("decoder now: {label}");
                if let Some(v) = lock(&sh.status).video.as_mut() {
                    v.hardware = !dec.software();
                    v.decoder = label.clone();
                }
                pace.label = label;
            }
            // the typed path also learns, at the first frame, how frames reach the plane
            let decoding = dec.decoding();
            let changed = match lock(&sh.status).video.as_mut() {
                Some(v) if v.decoding.as_ref() != Some(&decoding) => {
                    v.decoding = Some(decoding);
                    true
                }
                Some(_) | None => false,
            };
            if changed {
                let _ = sh.events.send(PlayerEvent::Changed);
            }
        }
        if d.corrupt {
            let n = sh.corrupt.fetch_add(1, Ordering::Relaxed) + 1;
            log!(
                "corrupt frame {n} at {} ({})",
                ms(d.pts_us.unwrap_or(0)),
                if s.show_corrupt { "shown" } else { "dropped" }
            );
            if !s.show_corrupt {
                continue;
            }
        }
        let pts = d.pts_us.or(st.last_pts.map(|p| p + frame_us)).unwrap_or(0);
        st.last_pts = Some(pts);
        if st.holding || st.hold_from.is_some_and(|k| pts < k - frame_us / 2) {
            st.held += 1;
            continue;
        }
        if st.hold_from.take().is_some() {
            log!(
                "pictures again from {} after {} held back",
                ms(pts - sh.start_us),
                st.held
            );
            st.held = 0;
        }
        (st.nomem, st.nomem_reopens) = (0, 0);
        if let Some(t) = st.target {
            if pts < t - frame_us / 2 {
                st.skipped += 1;
                continue;
            }
            log!(
                "seek target reached at {} after {} frames decoded and not shown",
                ms(pts - sh.start_us),
                st.skipped
            );
            st.target = None;
        }
        if s.catch_up && dec.software() && behind(sh, dec, st, pts, frame_us, pace) {
            continue;
        }
        push_frame(
            sh,
            st.generation,
            FrameItem::Frame {
                generation: st.generation,
                pts_us: pts,
                decoded: d,
            },
        );
    }
}

/// A software decoder's frame against the running clock: true when it is too late to
/// queue (dropped, counted). Moves the catch-up levers as the governor says.
fn behind<P, D: VideoDecoder<Packet = P>>(
    sh: &Shared<P>,
    dec: &mut D,
    st: &DecodeState,
    pts: i64,
    frame_us: i64,
    pace: &mut Pace<'_>,
) -> bool {
    let tl = sh.tl();
    if tl.generation != st.generation || tl.priming || tl.paused || tl.start_us.is_none() {
        return false;
    }
    let now = pace.display.now_us();
    let Some(clock) = tl.clock.media_time_at(now) else {
        return false;
    };
    let v = pace.gov.frame(pts, clock, now, frame_us);
    sh.late_drops
        .store(pace.gov.dropped + pace.gov.skipped, Ordering::Relaxed);
    if let Some(level) = v.change {
        dec.catch_up(level);
        log!(
            "catch-up: {level} (the decoder is {} behind the clock)",
            ms(clock - pts)
        );
    }
    if v.drop {
        // the first, then a count at most every 5 s: a slow CPU drops many
        pace.unlogged_drops += 1;
        if pace
            .logged
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
        {
            log!(
                "dropped {} late frame(s), the last {} behind the clock at {} (catch-up {})",
                pace.unlogged_drops,
                ms(clock - pts),
                ms(pts - sh.start_us),
                pace.gov.level()
            );
            pace.unlogged_drops = 0;
            pace.logged = Some(Instant::now());
        }
        return true;
    }
    false
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AudioState {
    /// Waiting for the generation's start and its first packet that packs.
    Wait,
    /// Filling the PCM before starting it.
    Fill,
    Run,
    Paused,
    Drain,
    /// Played to the end of the stream (a seek starts it again).
    Ended,
    /// The sink failed: no audio until the next file; its packets are dropped.
    Dead,
}

/// How long the audio may hold the clock (no packet, or nothing to start the PCM with)
/// before the video goes on by the system clock and the audio joins it later.
const AUDIO_PATIENCE: Duration = Duration::from_secs(1);
/// The most silence written before the audio's first burst, or into a gap in the stream;
/// audio that starts (or resumes) later joins the running clock instead.
const MAX_LEAD_US: i64 = 2_000_000;
/// A jump forward in the audio's timestamps beyond this is a gap, filled with silence so the
/// audio clock stays on the stream's time (smaller ones are timestamp jitter).
const GAP_US: i64 = 100_000;
/// A start this close is slept to rather than looked for again (the fill step's looks are
/// 2 to 5 ms apart).
const JOIN_SLEEP_US: i64 = 6_000;
/// The least a pause's and a resume's rewinds leave queued (the hardware's margin when more),
/// and the least idle fill queued ahead of the stream's audio at a resume: the audio thread
/// may be this late between taking the PCM back and its next write (preempted, or held up by
/// a log line) before the PCM runs dry. A rewind that left only the margin (4 ms on the Pi)
/// ran it dry under load. Small, as it is part of what a pause and a resume take to be heard;
/// a seek keeps [`SEEK_KEEP_US`].
const REWIND_KEEP_US: u64 = 10_000;
/// What a seek's rewinds leave queued, and the least idle fill queued ahead of the new
/// position's audio when it goes on ([`Handover::Seek`]): enough for an audio thread held up
/// at a seek, at normal priority, while the decoder reopens, the demuxer reads ahead and the
/// UI draws on the same four cores. 10 ms ran the Pi's PCM dry at 5 of 91 seeks (2026-12-14):
/// the stream's first write behind it was a buffer of HBR (the lead-in), which alsa-lib's
/// iec958 plugin converts whole, about 6 ms on the Pi, before any of it reaches the PCM, and
/// the thread was late on top of that. Writes are now at most `outbox::WRITE_MAX_US` or one
/// burst (a TrueHD burst, 20 ms, is about 0.9 ms to convert on the Pi: 30,720 samples at the
/// host's measured 13.4 ns, scaled as the 6 ms were); 40 ms, a period of the Pi's PCM,
/// leaves the thread 39 ms of it to be late: four times what ran dry, and half the keep-alive's own level (two
/// periods topped up every few milliseconds), which never ran dry. The new position starts
/// moving up to 30 ms later than with 10 ms; a pause and a resume, whose delay is heard, keep
/// [`REWIND_KEEP_US`].
const SEEK_KEEP_US: u64 = 40_000;
/// Tries in a row for the stream's audio to go on after idle fill before the keep-alive
/// gives way to a cold start (each failed try is an underrun).
const LIVE_TRIES: u32 = 2;

/// Where the stream's audio goes on after idle fill ([`Audio::go_live`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Handover {
    /// A play after a pause kept alive: the sound is heard as soon as it can be.
    Resume,
    /// A seek's new position, its first frame on screen: a margin first.
    Seek,
}

impl Handover {
    /// Why, for the journal.
    fn why(self) -> &'static str {
        match self {
            Handover::Resume => "resumed",
            Handover::Seek => "the new position's audio is ready",
        }
    }

    /// What the rewind leaves queued and the least idle queued ahead of the stream's audio.
    fn keep_us(self) -> u64 {
        match self {
            Handover::Resume => REWIND_KEEP_US,
            Handover::Seek => SEEK_KEEP_US,
        }
    }
}

struct AudioRun<P> {
    generation: u64,
    state: AudioState,
    /// Media time of the first frame written in this run (lead-in included), set by the
    /// first packet that packs.
    base_us: i64,
    /// Frames the PCM took since `base_us`.
    written: u64,
    /// Frames the PCM took since it was last prepared (reset, recover): a start needs some.
    since_prepare: u64,
    eof: bool,
    hw_paused: bool,
    /// The video runs on the system clock; the audio joins it at its next packet.
    join: bool,
    /// A packet taken off the queue but not packed yet: the first wanted one while a seek
    /// primes or before the clock nears it, or the first after a long gap.
    held: Option<(PacketMeta, P)>,
    /// The stream time the next packet should start at (the last packed one's end).
    next_pts: Option<i64>,
    /// When the current wait for packets or data began (counted after priming).
    since: Instant,
    dropped: u64,
    pack_errors: u64,
}

impl<P> AudioRun<P> {
    fn new(generation: u64) -> Self {
        AudioRun {
            generation,
            state: AudioState::Wait,
            base_us: 0,
            written: 0,
            since_prepare: 0,
            eof: false,
            hw_paused: false,
            join: false,
            held: None,
            next_pts: None,
            since: Instant::now(),
            dropped: 0,
            pack_errors: 0,
        }
    }
}

/// The next item of `q` within `timeout`, as the audio thread of `generation` takes it: an
/// item of an older generation comes out as it is (the caller drops it, stale); one of a
/// newer generation (a seek made after the caller read the timeline) stays at the front for
/// the run of that generation, and nothing is taken.
fn pop_for<P>(q: &Queue<Item<P>>, generation: u64, timeout: Duration) -> Pop<Item<P>> {
    q.pop_unless(timeout, |item| item.generation() > generation)
}

/// The audio thread's state and devices.
struct Audio<'a, S: AudioSink> {
    sh: &'a Shared<S::Packet>,
    display: &'a Display,
    sink: S,
    rate: u32,
    /// `TERN_AUDIO_OFFSET_MS`: the clock the video follows is the audio's media time minus
    /// this (positive shows the video later).
    offset_us: i64,
    period: Duration,
    buffer_us: i64,
    a: AudioRun<S::Packet>,
    /// `TERN_AUDIO_KEEPALIVE`: whether a pause and a seek keep the PCM running on idle fill.
    keep: KeepAlive,
    /// The PCM runs on idle fill now; the stream's audio waits in the sink until it goes on.
    live: bool,
    /// Since when it is kept alive while paused (the limit counts from there).
    paused_since: Option<Instant>,
    /// Times in a row the stream's audio failed to go on after idle fill (`go_live`): counted
    /// from the last pause, seek or keep-alive's end, so only the retry's own failures add up.
    live_fails: u32,
}

fn audio_thread<S: AudioSink>(
    sh: Arc<Shared<S::Packet>>,
    sink: S,
    display: Arc<Display>,
    offset_us: i64,
    keep: KeepAlive,
) where
    S::Packet: Send + 'static,
{
    let rate = sink.rate().max(1);
    let per_us = |frames: u64| frames.saturating_mul(1_000_000) / u64::from(rate);
    let mut au = Audio {
        sh: &sh,
        display: &display,
        rate,
        offset_us,
        period: Duration::from_micros(per_us(sink.period_frames().max(1))),
        buffer_us: per_us(sink.buffer_frames()) as i64,
        sink,
        a: AudioRun::new(u64::MAX),
        keep,
        live: false,
        paused_since: None,
        live_fails: 0,
    };
    while !sh.stopped() && !sh.audio_stop.load(Ordering::Acquire) {
        let tl = sh.tl();
        if tl.generation != au.a.generation {
            au.new_generation(&tl);
            continue;
        }
        match au.a.state {
            AudioState::Wait => au.wait(&tl),
            AudioState::Fill => au.fill_step(&tl),
            AudioState::Run => au.run(&tl),
            AudioState::Paused => au.paused(&tl),
            AudioState::Drain => au.drain(&tl),
            AudioState::Ended | AudioState::Dead => au.idle(&tl),
        }
    }
    log!(
        "audio thread done: {} underruns",
        sh.underruns.load(Ordering::Relaxed)
    );
}

impl<S: AudioSink> Audio<'_, S> {
    /// The audio queue's next item within `timeout`, for this run's generation:
    /// [`pop_for`].
    fn pop(&self, timeout: Duration) -> Pop<Item<S::Packet>> {
        pop_for(&self.sh.audio_q, self.a.generation, timeout)
    }

    fn media_end(&self) -> i64 {
        self.a.base_us + (self.a.written.saturating_mul(1_000_000) / u64::from(self.rate)) as i64
    }

    fn new_generation(&mut self, tl: &Timeline) {
        let dead = self.a.state == AudioState::Dead;
        let first = self.a.generation == u64::MAX;
        // a running PCM stays alive through the seek (or a paused one kept alive)
        let running = self.live || matches!(self.a.state, AudioState::Run | AudioState::Drain);
        self.a = AudioRun::new(tl.generation);
        self.live_fails = 0;
        if dead {
            self.a.state = AudioState::Dead;
        } else if !first && running && self.may_keep_alive(tl) {
            if let Err(e) = self.seek_live(tl) {
                self.live_error(tl, e);
            }
        } else if !first && let Err(e) = self.sink.reset() {
            self.live = false;
            self.die(tl, &format!("the sink can't be reset: {e}"));
        }
    }

    /// Whether a pause or a seek now keeps the PCM alive.
    fn may_keep_alive(&self, tl: &Timeline) -> bool {
        self.keep.is_on()
            && self.sink.can_keep_alive()
            && !(tl.paused && self.sh.audio_release.load(Ordering::Acquire))
    }

    /// A seek kept alive: the old position's audio goes (what the PCM still may give back
    /// beyond [`SEEK_KEEP_US`], and what waits), a fresh packer starts, and idle fill runs
    /// until the new position's audio is ready. The journal's line comes after the idle is
    /// written: a log line may wait on the journal.
    fn seek_live(&mut self, tl: &Timeline) -> Result<(), SinkError> {
        self.sink.rewind(false, self.keep_frames(SEEK_KEEP_US))?;
        self.sink
            .restart_packer()
            .map_err(|e| SinkError::Fatal(e.to_string()))?;
        let starts = !self.live;
        self.live = true;
        let fed = self.feed_idle(tl);
        if starts && self.live {
            log!(
                "keep-alive starts: a seek; the PCM runs on with {}",
                self.sink.idle_name()
            );
        }
        fed
    }

    /// Kept alive: two periods of idle fill queued in the PCM at least (after the rest of a
    /// unit partly written, which can't be cut), and the PCM started again after an underrun.
    /// The limit while paused and [`PlayerControl::release_audio`] end it here.
    fn feed_idle(&mut self, tl: &Timeline) -> Result<(), SinkError> {
        if !tl.paused {
            self.paused_since = None;
        } else {
            // paused: no try to go on until the next play, which starts afresh (the retry
            // after a failed one never runs paused, so its count stays bounded)
            self.live_fails = 0;
            if self.paused_since.is_none() {
                self.paused_since = Some(Instant::now());
            }
        }
        let over = match (self.paused_since, self.keep.limit()) {
            (Some(t), Some(limit)) => t.elapsed() >= limit,
            _ => false,
        };
        let released = tl.paused && self.sh.audio_release.load(Ordering::Acquire);
        if over || released {
            let why = if released {
                "released while paused (the TV's standby)".to_string()
            } else {
                format!(
                    "paused for {} min, the limit",
                    self.keep.limit().map_or(0, |d| d.as_secs() / 60)
                )
            };
            self.stop_live(tl, &why);
            return Ok(());
        }
        let st = self.sink.status()?;
        if st.xrun {
            return Err(SinkError::Underrun);
        }
        let queued = st.delay_frames.max(0) as u64;
        let top_up = idle_top_up(queued, 2 * self.sink.period_frames(), self.sink.idle_unit());
        if top_up > 0 && !self.sink.idle_first() {
            self.sink.idle(top_up);
        }
        loop {
            let idle = self.sink.idle_first();
            if !idle && !self.sink.front_started() {
                break;
            }
            let n = self.sink.write()? as u64;
            if !idle {
                self.a.written += n;
            }
            if n == 0 {
                break;
            }
        }
        if !st.running {
            self.sink.start()?;
        }
        Ok(())
    }

    /// The stream's audio goes on after the idle fill: what idle the PCM may give back
    /// beyond the hand-over's keep goes, a little more is added so that the first real frame
    /// plays when the clock puts the frames due on vblanks (and at least the keep is queued,
    /// [`Handover::keep_us`], so the stream's audio is written behind it before the PCM can
    /// run dry), the clock is published from what the PCM then holds (the idle ahead plays
    /// before the first real frame, so idle fill is never media time), and the stream's audio
    /// is written. The clock goes out before the stream's audio: writing a buffer of it takes
    /// a while (alsa-lib's iec958 plugin converts each write; the thread may be preempted),
    /// and a clock published after it came, on the Pi, after the vblank the stream's first
    /// frame played at, so the presenter decided that vblank without it and dropped the frame
    /// due there one vblank later. An underrun on the way stops the clock again.
    fn go_live(&mut self, tl: &Timeline, handover: Handover) {
        let mut was_running = false;
        let mut published = false;
        let keep_us = handover.keep_us();
        let r = (|| -> Result<(u64, i64, u64, i64), SinkError> {
            let (_, real) = self.sink.rewind(true, self.keep_frames(keep_us))?;
            self.a.written = self.a.written.saturating_sub(real);
            let st = self.sink.status()?;
            if st.xrun {
                return Err(SinkError::Underrun);
            }
            was_running = st.running;
            let at = if st.tstamp_us > 0 {
                st.tstamp_us
            } else {
                self.display.now_us()
            };
            let q_us = self.frames_us(st.delay_frames.max(0) as u64);
            let media = self.media_end() - self.offset_us;
            let grid = *lock(&self.sh.grid);
            let mut extra = match (grid, self.sh.anchor_for(tl)) {
                (Some(g), Some(frame)) => g.wait_for(at + q_us, media, frame),
                _ => 0,
            };
            let least = keep_us as i64;
            if q_us + extra < least {
                // whole refreshes keep the placement
                extra += match grid {
                    Some(g) => {
                        let r = g.period_us.max(1);
                        (least - q_us - extra + r - 1) / r * r
                    }
                    None => least - q_us - extra,
                };
            }
            // in the sink's idle units (a run of 64 frames on HBR, a whole burst of empty MAT
            // frames: 20 ms), the nearest to the placement, never below the keep
            let unit = self.sink.idle_unit().max(1);
            let want = (extra.max(0) as u64).saturating_mul(u64::from(self.rate)) / 1_000_000;
            let mut frames = (want + unit / 2) / unit * unit;
            if (st.delay_frames.max(0) as u64) + frames < self.keep_frames(keep_us) {
                frames = want.div_ceil(unit) * unit;
            }
            self.sink.idle(frames);
            while self.sink.idle_first() || self.sink.front_started() {
                let idle = self.sink.idle_first();
                let n = self.sink.write()? as u64;
                if !idle {
                    // the rest of a burst of the stream the rewind cut goes out before the
                    // idle: the stream's, so counted, or the clock would stay behind by it
                    self.a.written += n;
                }
                if n == 0 {
                    break;
                }
            }
            if !st.running {
                self.sink.start()?;
            }
            // all the PCM holds plays before what `fill` writes next: idle, at most after the
            // rest of a burst the rewind cut; the clock from it, before the stream's audio
            let st = self.sink.status()?;
            if st.xrun {
                return Err(SinkError::Underrun);
            }
            let idle = st.delay_frames.max(0) as u64;
            let idle_at = if st.tstamp_us > 0 {
                st.tstamp_us
            } else {
                self.display.now_us()
            };
            self.publish(idle as i64, idle_at);
            published = true;
            // the stream's audio behind it, then the clock again from all the PCM holds
            self.live = false;
            self.fill()?;
            let st = self.sink.status()?;
            if st.xrun {
                return Err(SinkError::Underrun);
            }
            let at = if st.tstamp_us > 0 {
                st.tstamp_us
            } else {
                self.display.now_us()
            };
            Ok((idle, idle_at, st.delay_frames.max(0) as u64, at))
        })();
        let (idle, idle_at, delay, at) = match r {
            Ok(v) => v,
            Err(e) => {
                if published {
                    // the clock stands again until the stream's audio goes on, and the
                    // presenter starts afresh on the next one (frames it showed by this one
                    // came early)
                    let before = tl.clock;
                    self.sh.update_for(self.a.generation, |t| {
                        t.clock = before;
                        t.clock_restarts = t.clock_restarts.wrapping_add(1);
                    });
                }
                if matches!(e, SinkError::Underrun) && self.live_fails + 1 >= LIVE_TRIES {
                    // the same again: the keep-alive gives way, the PCM dropped as without it
                    // (at a resume with the sink reset, so nothing taken back at the pause is
                    // replayed as a new run's)
                    let n = self.sh.underruns.fetch_add(1, Ordering::Relaxed) + 1;
                    log!("audio underrun {n} as the stream's audio went on, {LIVE_TRIES} in a row");
                    // after a seek `stop_live` keeps the stream's audio, a unit partly written
                    // to go whole: a head `fill` wrote before the underrun would go out and
                    // count twice. Not in practice: `fill` stops mid-unit only on a full PCM,
                    // and an underrun before the status read after it takes the whole buffer
                    // playing out in between. A `recover` before it wouldn't help
                    // (`drop_idle` restarts the unit anyway); one instead of it would leave
                    // idle fill queued that the cold start's clock doesn't count
                    self.stop_live(tl, "the stream's audio can't go on after the idle fill");
                    return;
                }
                // still kept alive (`live` is off above only for `fill`): after an underrun
                // the next pass goes on from idle fill again. What the stream wrote before
                // it is counted in `written`, so the clock it then publishes stays right
                // (a write the PCM took after it ran dry never plays: the sound and the
                // clock skip it together, at most `outbox::WRITE_MAX_US` or one burst); the
                // cold path would replay the packed audio as a new run's
                self.live_fails += 1;
                self.live = true;
                self.live_error(tl, e);
                return;
            }
        };
        self.live_fails = 0;
        self.publish(delay as i64, at);
        log!(
            "keep-alive ends: {}; the stream's audio follows {} of idle fill",
            handover.why(),
            ms(self.frames_us(idle))
        );
        if handover == Handover::Resume {
            // what the Pi did between the key and the sound: past this the sound system's
            // own lock on the stream is what's left
            let played = self.sh.played_at_us.load(Ordering::Acquire);
            let lag = if played > 0 { idle_at - played } else { 0 };
            log!(
                "resume timing: the play command {} ago; the stream's first frame on the wire {} after it; the PCM {} through the pause",
                ms(lag),
                ms(lag + self.frames_us(idle)),
                if was_running {
                    "ran on idle fill"
                } else {
                    "had stopped"
                }
            );
        }
        self.live = false;
        self.paused_since = None;
        self.a.since_prepare = self.a.since_prepare.max(1);
        self.a.join = false;
        self.a.state = AudioState::Run;
    }

    /// A pause kept alive: the stream's audio the PCM may give back goes back into the sink
    /// (to a burst's start), and the clock stands where the audio left in the PCM ends (at
    /// most what a rewind keeps and a burst after the pause, the rest of a burst the PCM took
    /// back only in part included); idle fill follows it, and then the journal's line (a log
    /// line may wait on the journal while the PCM holds only what the rewind kept).
    fn pause_live(&mut self, tl: &Timeline) {
        let r = self.sink.rewind(true, self.keep_frames(REWIND_KEEP_US));
        let (back, real) = match r {
            Ok(v) => v,
            Err(e) => {
                self.live_error(tl, e);
                return;
            }
        };
        self.a.written = self.a.written.saturating_sub(real);
        self.live = true;
        self.paused_since = Some(Instant::now());
        self.a.state = AudioState::Paused;
        // the PCM took back less than asked and cut a burst: its rest goes out before the
        // idle fill (a burst is never torn) and plays, so the clock stands after it
        let cut = self.a.written;
        let mut rest = Ok(());
        while self.sink.front_started() && !self.sink.idle_first() {
            match self.sink.write() {
                Ok(0) => break,
                Ok(n) => self.a.written += n as u64,
                Err(e) => {
                    rest = Err(e);
                    break;
                }
            }
        }
        let media = self.media_end() - self.offset_us;
        let now = self.display.now_us();
        let left = tl.clock.media_time_at(now).map_or(0, |v| media - v);
        self.sh.update_for(self.a.generation, |t| {
            t.clock = PlaybackClock::Paused { media_us: media }
        });
        let rest_us = self.frames_us(self.a.written - cut);
        let fed = rest.and_then(|()| self.feed_idle(tl));
        if self.live {
            log!(
                "keep-alive starts: paused; {} of the stream's audio taken back, {} still to play ({} of it the rest of a burst the rewind cut), then {}",
                ms(self.frames_us(back.min(real))),
                ms(left),
                ms(rest_us),
                self.sink.idle_name()
            );
        }
        if let Err(e) = fed {
            self.live_error(tl, e);
        }
    }

    /// The keep-alive ends without the stream going on (the limit, a release, an end): the
    /// PCM is dropped as a pause without keep-alive drops it. Paused, the audio then joins
    /// the clock at the next play; while a seek fills, what is packed stays and is written
    /// to the stopped PCM as before.
    fn stop_live(&mut self, tl: &Timeline, why: &str) {
        self.live = false;
        self.paused_since = None;
        self.live_fails = 0;
        log!("keep-alive stops: {why}; the PCM is dropped");
        if self.a.state == AudioState::Paused {
            match self.sink.reset() {
                Ok(()) => {
                    self.a.since_prepare = 0;
                    self.a.hw_paused = false;
                }
                Err(e) => self.die(tl, &format!("the sink can't be reset: {e}")),
            }
        } else {
            match self.sink.stop_idle() {
                Ok(()) => self.a.since_prepare = 0,
                Err(e) => self.die(tl, &format!("the sink can't be reset: {e}")),
            }
        }
    }

    /// A write or status that failed while kept alive: an underrun starts the idle fill
    /// again (counted, as any underrun); anything else ends the audio.
    fn live_error(&mut self, tl: &Timeline, e: SinkError) {
        match e {
            SinkError::Underrun => {
                let n = self.sh.underruns.fetch_add(1, Ordering::Relaxed) + 1;
                log!("audio underrun {n} while kept alive: the idle fill starts again");
                if let Err(e) = self.sink.recover() {
                    self.live = false;
                    self.die(tl, &format!("can't recover: {e}"));
                }
            }
            SinkError::Fatal(e) => {
                self.live = false;
                self.die(tl, &format!("the sink failed while kept alive: {e}"));
            }
        }
    }

    /// Played out: the video goes on by the system clock from where the clock is.
    fn end(&mut self, tl: &Timeline, why: &str) {
        let now = self.display.now_us();
        let media = tl
            .clock
            .position_at(now)
            .or(tl.start_us)
            .unwrap_or(self.sh.start_us);
        log!(
            "audio ended ({why}); the video follows the system clock from {}",
            ms(media - self.sh.start_us)
        );
        self.sh.update_for(self.a.generation, |t| {
            t.audio_ended = true;
            t.audio_ready = true;
            t.clock = if t.paused {
                PlaybackClock::Paused { media_us: media }
            } else {
                PlaybackClock::Free {
                    media_us: media,
                    mono_us: now,
                }
            };
        });
        self.a.state = AudioState::Ended;
    }

    /// The sink failed: audio off for this file, its packets no longer read.
    fn die(&mut self, tl: &Timeline, why: &str) {
        self.live = false;
        self.end(tl, why);
        self.a.state = AudioState::Dead;
        // from now on the session runs as if the file had no audio (later seeks too)
        self.sh.has_audio.store(false, Ordering::Release);
        // the file may be over now, if its video is
        self.sh.bell.ring();
        self.sh.audio_drop.store(true, Ordering::Release);
        self.sh.audio_q.clear();
        {
            let mut st = lock(&self.sh.status);
            if let Some(a) = st.audio.as_mut() {
                a.passthrough = false;
                (a.wire_rate, a.wire_channels, a.hbr) = (0, 0, false);
                a.downmix.clear();
                a.note = format!("the audio output failed: {why}");
                a.failed = Some(None);
            }
        }
        let failure = Failure::new(FailureKind::AudioSink, None, why);
        let _ = self
            .sh
            .events
            .send(PlayerEvent::Fallback(failure, Fallback::Silent));
    }

    /// Keeps a system clock in step with pause and play while the audio doesn't drive it.
    fn follow_pause(&self, tl: &Timeline) {
        let paused_clock = matches!(tl.clock, PlaybackClock::Paused { .. });
        let free_clock = matches!(tl.clock, PlaybackClock::Free { .. });
        if (tl.paused && free_clock) || (!tl.paused && paused_clock) {
            let now = self.display.now_us();
            let sh = self.sh;
            sh.update_for(self.a.generation, |t| {
                t.clock = if t.paused {
                    t.clock.paused_at(now)
                } else {
                    sh.on_grid(t, t.clock.free_from(now))
                }
            });
        }
    }

    /// Nothing to play for a while: the video goes on by the system clock and the audio
    /// joins it at its next packet.
    fn free_run(&mut self, tl: &Timeline, why: &str) {
        if self.live {
            // the audio joins the clock from a stopped PCM, as without keep-alive
            self.stop_live(tl, why);
        }
        let now = self.display.now_us();
        let media = match tl.clock {
            PlaybackClock::Paused { media_us } => media_us,
            PlaybackClock::Stopped => tl.start_us.unwrap_or(self.sh.start_us),
            other => other.media_time_at(now).unwrap_or(self.sh.start_us),
        };
        log!(
            "{why}: the video goes on by the system clock from {}; the audio joins it later",
            ms(media - self.sh.start_us)
        );
        // a clock that ran goes on as it was; one that stood (paused, not started) starts on
        // the vblanks
        let stood = !matches!(
            tl.clock,
            PlaybackClock::Audio(_) | PlaybackClock::Free { .. }
        );
        let sh = self.sh;
        sh.update_for(self.a.generation, |t| {
            t.audio_ready = true;
            let free = PlaybackClock::Free {
                media_us: media,
                mono_us: now,
            };
            t.clock = if t.paused {
                PlaybackClock::Paused { media_us: media }
            } else if stood {
                sh.on_grid(t, free)
            } else {
                free
            };
        });
        self.a.join = true;
        self.a.since = Instant::now();
    }

    fn pack_error(&mut self, pts: i64, e: &MediaError) {
        self.a.pack_errors += 1;
        // TrueHD refuses every packet before its next major sync after a start (30 to 118
        // on the Pi): the first says why and the start's line counts them all; later ones
        // are errors of the stream, logged as before
        let waiting = self.a.state == AudioState::Wait;
        if self.a.pack_errors == 1
            || (!waiting && (self.a.pack_errors <= 10 || self.a.pack_errors.is_power_of_two()))
        {
            log!(
                "audio packet at {} not packed ({} so far): {e}",
                ms(pts - self.sh.start_us),
                self.a.pack_errors
            );
        }
    }

    /// While a seek primes: drops the packets that end before the target, holds the first
    /// one that doesn't, so the demuxer can read on to the video it needs.
    fn skip_before(&mut self, target: i64) {
        while self.a.held.is_none() {
            match self.pop(Duration::ZERO) {
                Pop::Item(Item::Packet {
                    generation,
                    meta,
                    pkt,
                }) if generation == self.a.generation => {
                    let pts = meta.pts_us.unwrap_or(target);
                    if sync::audio_packet_wanted(pts, meta.duration_us, target) {
                        self.a.held = Some((meta, pkt));
                    } else {
                        self.a.dropped += 1;
                    }
                }
                Pop::Item(Item::End { generation }) if generation == self.a.generation => {
                    self.a.eof = true;
                    return;
                }
                // an older generation's: stale
                Pop::Item(_) => {}
                Pop::Empty | Pop::Closed => return,
            }
        }
    }

    fn wait(&mut self, tl: &Timeline) {
        if tl.priming {
            self.a.since = Instant::now();
        }
        if self.live
            && let Err(e) = self.feed_idle(tl)
        {
            self.live_error(tl, e);
            return;
        }
        if self.a.join {
            self.follow_pause(tl);
        }
        let Some(start) = tl.start_us else {
            if let Some(target) = tl.target_us {
                self.skip_before(target);
            }
            self.sh.sleep(Duration::from_millis(5));
            return;
        };
        if self.a.eof && self.a.held.is_none() {
            self.end(tl, "the stream ends before the start");
            return;
        }
        let stalled = matches!(
            tl.clock,
            PlaybackClock::Stopped | PlaybackClock::Paused { .. }
        );
        if !tl.priming && !self.a.join && stalled && self.a.since.elapsed() > AUDIO_PATIENCE {
            let why = format!(
                "no audio packet for {} ms",
                self.a.since.elapsed().as_millis()
            );
            self.free_run(tl, &why);
            return;
        }
        // the media time the first frame written will play at: the generation's start, or,
        // when joining a running system clock, where that clock will be once the PCM is full
        let now = self.display.now_us();
        // (paused, the clock's frozen position: the PCM starts when play resumes and the
        // clock reaches the audio's first frame)
        let ref_us = if self.a.join {
            tl.clock
                .position_at(now)
                .map_or(start, |v| v + self.offset_us + self.buffer_us)
        } else {
            start
        };
        let item = match self.a.held.take() {
            Some((meta, pkt)) => Pop::Item(Item::Packet {
                generation: self.a.generation,
                meta,
                pkt,
            }),
            None => self.pop(Duration::from_millis(20)),
        };
        match item {
            Pop::Item(Item::Packet {
                generation,
                meta,
                pkt,
            }) if generation == self.a.generation => {
                let pts = meta.pts_us.unwrap_or(ref_us);
                if !sync::audio_packet_wanted(pts, meta.duration_us, ref_us) {
                    self.a.dropped += 1;
                    return;
                }
                if pts - ref_us > MAX_LEAD_US {
                    // starts too late for a lead-in: held until the running clock nears it
                    self.a.held = Some((meta, pkt));
                    if !self.a.join {
                        self.sh
                            .update_for(self.a.generation, |t| t.audio_ready = true);
                        if !tl.priming {
                            let why =
                                format!("the audio starts {} after the video", ms(pts - ref_us));
                            self.free_run(tl, &why);
                        }
                    }
                    self.sh.sleep(Duration::from_millis(5));
                    return;
                }
                // the base is set by the first packet that packs (TrueHD refuses packets
                // before its first major sync); the lead-in goes out before its burst
                let asked = sync::audio_lead_in_frames(pts, ref_us, self.rate, MAX_LEAD_US);
                let lead = match self.sink.pack(pkt, asked) {
                    Ok(n) => n,
                    Err(e) => {
                        self.pack_error(pts, &e);
                        return;
                    }
                };
                self.a.next_pts = Some(pts + meta.duration_us.max(0));
                // the first frame written plays at the packet's time less the lead-in queued
                // (rounded up to the wire's runs on HBR: up to 64 frames more than asked)
                self.a.base_us =
                    pts - (lead.saturating_mul(1_000_000) / u64::from(self.rate)) as i64;
                self.a.written = 0;
                log!(
                    "audio of generation {} starts at {} for {} at {}{}: {} lead-in frames, {} packets dropped, {} refused",
                    self.a.generation,
                    ms(pts - self.sh.start_us),
                    if self.a.join {
                        "the running clock"
                    } else {
                        "video"
                    },
                    ms(ref_us - self.sh.start_us),
                    if self.a.join { " (joining)" } else { "" },
                    lead,
                    self.a.dropped,
                    self.a.pack_errors
                );
                self.a.state = AudioState::Fill;
                self.a.since = Instant::now();
            }
            Pop::Item(Item::End { generation }) if generation == self.a.generation => {
                self.end(tl, "no audio after the start")
            }
            // an older generation's item (stale), or none
            Pop::Item(_) | Pop::Empty | Pop::Closed => {}
        }
    }

    /// Writes what is pending and packs more until the PCM is full (`Ok(true)`) or nothing
    /// is queued (`Ok(false)`).
    fn fill(&mut self) -> Result<bool, SinkError> {
        loop {
            let idle = self.sink.idle_first();
            if self.sink.pending_bytes() > 0 && (!self.live || idle || self.sink.front_started()) {
                let n = self.sink.write()? as u64;
                if !idle {
                    self.a.written += n;
                    self.a.since_prepare += n;
                }
                if n == 0 {
                    return Ok(true);
                }
                continue;
            }
            if self.live && self.sink.real_pending_frames() >= self.sink.buffer_frames() {
                return Ok(true);
            }
            if self.a.eof || self.a.held.is_some() {
                return Ok(false);
            }
            match self.pop(Duration::ZERO) {
                Pop::Item(Item::Packet {
                    generation,
                    meta,
                    pkt,
                }) if generation == self.a.generation => {
                    let gap = match (meta.pts_us, self.a.next_pts) {
                        (Some(pts), Some(next)) => pts - next,
                        _ => 0,
                    };
                    if gap > MAX_LEAD_US {
                        // too long to fill: play out what is buffered, then rejoin
                        log!(
                            "a gap of {} in the audio at {}: playing out, then joining the running clock",
                            ms(gap),
                            ms(meta.pts_us.unwrap_or(0) - gap - self.sh.start_us)
                        );
                        self.a.held = Some((meta, pkt));
                        return Ok(false);
                    }
                    // the zeros go before the bytes this packet produces. TrueHD's packer
                    // holds packets until a MAT frame (20 ms) is full, so when this packet
                    // completes one, packets from before the gap play after the zeros: off
                    // by up to one burst (a MAT frame can't be cut short to flush it)
                    let mut silence = 0;
                    if gap > GAP_US {
                        silence = (gap as u64).saturating_mul(u64::from(self.rate)) / 1_000_000;
                        log!(
                            "a gap of {} in the audio at {}: {silence} frames of silence",
                            ms(gap),
                            ms(meta.pts_us.unwrap_or(0) - gap - self.sh.start_us)
                        );
                    }
                    match self.sink.pack(pkt, silence) {
                        Ok(_) => {
                            let start = meta.pts_us.or(self.a.next_pts);
                            self.a.next_pts = start.map(|p| p + meta.duration_us.max(0));
                        }
                        Err(e) => self.pack_error(meta.pts_us.unwrap_or(0), &e),
                    }
                }
                Pop::Item(Item::End { generation }) if generation == self.a.generation => {
                    log!("audio: end of stream, {} frames written", self.a.written);
                    self.a.eof = true;
                }
                // an older generation's: stale
                Pop::Item(_) => {}
                Pop::Empty | Pop::Closed => return Ok(false),
            }
        }
    }

    fn fill_step(&mut self, tl: &Timeline) {
        if self.live {
            self.fill_live(tl);
            return;
        }
        if tl.priming {
            self.a.since = Instant::now();
        }
        if self.a.join {
            self.follow_pause(tl);
        }
        let full = match self.fill() {
            Ok(f) => f,
            Err(SinkError::Underrun) => {
                log!("the PCM ran dry while filling; preparing it again");
                if let Err(e) = self.sink.recover() {
                    self.die(tl, &format!("can't recover: {e}"));
                    return;
                }
                self.a.since_prepare = 0;
                false
            }
            Err(SinkError::Fatal(e)) => {
                self.die(tl, &format!("write failed: {e}"));
                return;
            }
        };
        if full || self.a.eof {
            self.sh
                .update_for(self.a.generation, |t| t.audio_ready = true);
        }
        if self.a.eof && self.a.since_prepare == 0 && self.sink.pending_bytes() == 0 {
            self.end(tl, "drained to the end");
            return;
        }
        let now = self.display.now_us();
        // when joining, the PCM starts as the video's clock reaches the audio's first frame,
        // to the sleep's precision rather than the next look's: the audio takes the clock
        // over where it stands on the vblanks
        let until_due = if self.a.join {
            tl.clock
                .media_time_at(now)
                .map_or(0, |v| self.a.base_us - (v + self.offset_us))
        } else {
            0
        };
        let due = until_due <= JOIN_SLEEP_US;
        let waited = self.a.since.elapsed() > Duration::from_millis(300);
        if !tl.priming
            && !tl.paused
            && self.a.since_prepare > 0
            && (full || self.a.eof || waited)
            && due
        {
            if until_due > 0 {
                thread::sleep(Duration::from_micros(until_due as u64));
            }
            let planned = !self.a.join && self.plan_start(tl, now);
            if planned && self.sh.tl().generation != self.a.generation {
                return;
            }
            if planned && (self.sh.tl().paused || self.sh.stopped()) {
                // paused while it waited: the clock stands where the audio would have begun
                let at = self.media_end() - self.offset_us - self.frames_us(self.a.since_prepare);
                self.sh.update_for(self.a.generation, |t| {
                    t.clock = PlaybackClock::Paused { media_us: at }
                });
                return;
            }
            match self.sink.start() {
                Ok(()) => {
                    log!(
                        "audio running{}: {} frames ({}) in the PCM",
                        if self.a.join {
                            ", joined the running clock"
                        } else {
                            ""
                        },
                        self.a.since_prepare,
                        ms(
                            (self.a.since_prepare.saturating_mul(1_000_000) / u64::from(self.rate))
                                as i64
                        )
                    );
                    self.a.state = AudioState::Run;
                    self.a.join = false;
                }
                // nothing in the PCM after all: fill on, the audio isn't over
                Err(SinkError::Underrun) => {
                    log!("the PCM had nothing to start with; filling on");
                    if planned {
                        self.sh
                            .update_for(self.a.generation, |t| t.clock = tl.clock);
                    }
                }
                Err(SinkError::Fatal(e)) => self.die(tl, &format!("can't start the PCM: {e}")),
            }
            return;
        }
        if !tl.priming
            && !self.a.join
            && self.a.since_prepare == 0
            && self.a.since.elapsed() > AUDIO_PATIENCE
        {
            let why = format!(
                "no audio data for {} ms",
                self.a.since.elapsed().as_millis()
            );
            self.free_run(tl, &why);
            // a fresh packer: what it holds belongs to the old timeline
            if let Err(e) = self.sink.reset() {
                self.die(tl, &format!("the sink can't be reset: {e}"));
                return;
            }
            self.a.state = AudioState::Wait;
            return;
        }
        self.sh
            .sleep(Duration::from_millis(if full { 2 } else { 5 }));
    }

    /// Filling while kept alive: the PCM runs on idle fill, the stream's audio waits in the
    /// sink (a buffer's worth) and goes on when the video can: [`Audio::go_live`].
    fn fill_live(&mut self, tl: &Timeline) {
        if tl.priming {
            self.a.since = Instant::now();
        }
        if let Err(e) = self.feed_idle(tl) {
            self.live_error(tl, e);
            return;
        }
        if !self.live {
            return;
        }
        let full = match self.fill() {
            Ok(f) => f,
            Err(e) => {
                self.live_error(tl, e);
                return;
            }
        };
        if full || self.a.eof {
            self.sh
                .update_for(self.a.generation, |t| t.audio_ready = true);
        }
        let real = self.sink.real_pending_frames();
        if self.a.eof && real == 0 {
            self.stop_live(tl, "the stream ends");
            self.end(tl, "drained to the end");
            return;
        }
        let waited = self.a.since.elapsed() > Duration::from_millis(300);
        if !tl.priming && !tl.paused && real > 0 && (full || self.a.eof || waited) {
            self.go_live(tl, Handover::Seek);
            return;
        }
        if !tl.priming && real == 0 && self.a.since.elapsed() > AUDIO_PATIENCE {
            let why = format!(
                "no audio data for {} ms",
                self.a.since.elapsed().as_millis()
            );
            self.free_run(tl, &why);
            if let Err(e) = self.sink.reset() {
                self.die(tl, &format!("the sink can't be reset: {e}"));
                return;
            }
            self.a.state = AudioState::Wait;
            return;
        }
        // paused (a seek made while paused): nothing goes on before the play, so the idle
        // fill is topped up as `paused` tops it up; each pass packs all that is queued
        self.sh.sleep(if tl.paused {
            (self.period / 2).min(Duration::from_millis(20))
        } else {
            Duration::from_millis(if full { 2 } else { 5 })
        });
    }

    fn publish(&self, delay_frames: i64, tstamp_us: i64) {
        let tstamp = if tstamp_us > 0 {
            tstamp_us
        } else {
            self.display.now_us()
        };
        let snap = AudioClockSnapshot {
            written_end_us: self.media_end() - self.offset_us,
            delay_frames,
            rate: self.rate,
            tstamp_us: tstamp,
        };
        self.sh
            .update_for(self.a.generation, |t| t.clock = PlaybackClock::Audio(snap));
    }

    /// `us` ([`REWIND_KEEP_US`], [`SEEK_KEEP_US`]) in frames.
    fn keep_frames(&self, us: u64) -> u64 {
        us * u64::from(self.rate) / 1_000_000
    }

    fn frames_us(&self, frames: u64) -> i64 {
        (frames.saturating_mul(1_000_000) / u64::from(self.rate)) as i64
    }

    /// Before a cold start (a file's start, a seek's, a refill after an underrun): publishes
    /// the clock the PCM will give, then waits (less than a refresh) until starting it puts
    /// the generation's frames due on vblanks. The presenter's decisions see that clock
    /// before it runs: the first frame after the start goes up at the vblank it is due at,
    /// not one refresh later because the decision for that vblank came before the clock (the
    /// frame dropped 16 frames into every start on the Pi). `false` without a vblank seen yet
    /// (nothing waited, nothing published).
    fn plan_start(&mut self, tl: &Timeline, now: i64) -> bool {
        // the presenter asks for a vblank event each refresh from its start: the first is
        // at most a few refreshes away
        let looked = Instant::now();
        while lock(&self.sh.grid).is_none()
            && looked.elapsed() < Duration::from_millis(200)
            && !self.sh.stopped()
        {
            thread::sleep(Duration::from_millis(2));
        }
        let now = if looked.elapsed() > Duration::from_millis(1) {
            self.display.now_us()
        } else {
            now
        };
        let grid = *lock(&self.sh.grid);
        let (Some(g), Some(frame)) = (grid, self.sh.anchor_for(tl)) else {
            return false;
        };
        let queued = self.a.since_prepare;
        let media = self.media_end() - self.offset_us - self.frames_us(queued);
        let at = now + g.wait_for(now, media, frame);
        self.publish(queued as i64, at);
        let wait = at - self.display.now_us();
        if wait > 0 {
            thread::sleep(Duration::from_micros(wait as u64));
        }
        true
    }

    fn pause_now(&mut self, tl: &Timeline) {
        if self.may_keep_alive(tl) {
            self.pause_live(tl);
            return;
        }
        let now = self.display.now_us();
        match self.sink.pause(true) {
            Ok(true) => self.a.hw_paused = true,
            Ok(false) => {
                self.a.hw_paused = false;
                if let Err(e) = self.sink.reset() {
                    self.die(tl, &format!("can't stop for the pause: {e}"));
                    return;
                }
                self.a.since_prepare = 0;
            }
            Err(e) => {
                self.die(tl, &format!("can't pause: {e}"));
                return;
            }
        }
        log!(
            "audio paused ({})",
            if self.a.hw_paused {
                "in the hardware"
            } else {
                "dropped; refilled on play"
            }
        );
        self.sh
            .update_for(self.a.generation, |t| t.clock = t.clock.paused_at(now));
        self.a.state = AudioState::Paused;
    }

    fn underrun(&mut self, tl: &Timeline) {
        let n = self.sh.underruns.fetch_add(1, Ordering::Relaxed) + 1;
        let media = self.media_end() - self.offset_us;
        log!(
            "audio underrun {n} at {}: refilling",
            ms(media - self.sh.start_us)
        );
        self.sh
            .update(|t| t.clock = PlaybackClock::Paused { media_us: media });
        match self.sink.recover() {
            Ok(()) => {
                self.a.since_prepare = 0;
                self.a.state = AudioState::Fill;
                self.a.since = Instant::now();
            }
            Err(e) => self.die(tl, &format!("can't recover: {e}")),
        }
    }

    fn run(&mut self, tl: &Timeline) {
        if tl.paused {
            self.pause_now(tl);
            return;
        }
        let before = self.a.written;
        let status = match self.fill().and_then(|_| self.sink.status()) {
            Ok(st) if !st.xrun => st,
            Ok(_) | Err(SinkError::Underrun) => {
                self.underrun(tl);
                return;
            }
            Err(SinkError::Fatal(e)) => {
                self.die(tl, &format!("the sink failed: {e}"));
                return;
            }
        };
        self.publish(status.delay_frames, status.tstamp_us);
        if (self.a.eof || self.a.held.is_some()) && self.sink.pending_bytes() == 0 {
            self.a.state = AudioState::Drain;
        } else if self.a.written == before {
            self.sink.wait(self.period);
            if self.sink.pending_bytes() == 0 {
                self.sh
                    .sleep(self.period.min(Duration::from_millis(10)) / 2);
            }
        }
    }

    fn paused(&mut self, tl: &Timeline) {
        if self.live {
            if tl.paused {
                if let Err(e) = self.feed_idle(tl) {
                    self.live_error(tl, e);
                }
                // a short look: a play goes live within 4 ms, not at the next period
                self.sh
                    .sleep((self.period / 2).min(Duration::from_millis(4)));
            } else {
                self.go_live(tl, Handover::Resume);
                log!("audio resumed");
            }
            return;
        }
        if tl.paused {
            self.sh.sleep(Duration::from_millis(20));
            return;
        }
        if self.a.hw_paused {
            // the PCM goes on from where it stopped: it does so when the clock it gives puts
            // the frames on the vblanks (at most a refresh later)
            // copied out: the presenter writes the grid at each event and must not wait
            let grid = *lock(&self.sh.grid);
            if let (PlaybackClock::Paused { media_us }, Some(g), Some(frame)) =
                (tl.clock, grid, self.sh.anchor_for(tl))
            {
                let wait = g.wait_for(self.display.now_us(), media_us, frame);
                thread::sleep(Duration::from_micros(wait.max(0) as u64));
            }
            match self.sink.pause(false) {
                Ok(_) => self.a.state = AudioState::Run,
                Err(e) => {
                    self.die(tl, &format!("can't resume: {e}"));
                    return;
                }
            }
        } else {
            // what the PCM and the packer held was dropped: the video goes on from where it
            // paused and the audio joins it at its next packet, with silence before it
            self.free_run(tl, "resumed after a pause that dropped the audio buffer");
            let generation = self.a.generation;
            self.a = AudioRun::new(generation);
            self.a.join = true;
        }
        log!("audio resumed");
    }

    fn drain(&mut self, tl: &Timeline) {
        if tl.paused {
            self.pause_now(tl);
            return;
        }
        match self.sink.status() {
            Ok(st) if st.running && !st.xrun && st.delay_frames > 0 => {
                self.publish(st.delay_frames, st.tstamp_us);
                self.sh.sleep(Duration::from_millis(10));
            }
            _ if self.a.held.is_some() => {
                // played out before a long gap: the clock runs free until the audio resumes
                self.free_run(tl, "the audio has a gap");
                if let Err(e) = self.sink.reset() {
                    self.die(tl, &format!("the sink can't be reset: {e}"));
                    return;
                }
                self.a.state = AudioState::Wait;
                self.a.next_pts = None;
            }
            _ => self.end(tl, "drained to the end"),
        }
    }

    /// Ended or dead: keeps taking packets so the demuxer never waits on this queue, and
    /// keeps the system clock in step with pause and play.
    fn idle(&mut self, tl: &Timeline) {
        self.follow_pause(tl);
        let _ = self.pop(Duration::from_millis(20));
    }
}

struct Presenter {
    sched: Scheduler,
    tracker: FlipTracker,
    generation: u64,
    /// `Timeline::clock_restarts` as last seen.
    clock_restarts: u32,
    last_flip: Option<i64>,
    shown_pts: Option<i64>,
    av_offset: i64,
    starving: u64,
    refresh_us: i64,
    frame_us: i64,
    trace: bool,
    /// Since when requests have gone without their event (None after an event).
    silent_since: Option<Instant>,
    /// Display errors in a row.
    errors: u32,
    /// The subtitle cue on the plane (its id), none when the plane is clear.
    sub_cue: Option<u64>,
}

/// No flip or vblank event for this long ends the session (the CRTC is gone).
const NO_EVENTS: Duration = Duration::from_secs(3);
/// Display errors in a row that end the session.
const DISPLAY_ERRORS: u32 = 50;

fn present_thread<P: Send + 'static>(
    sh: Arc<Shared<P>>,
    display: Arc<Display>,
    cfg: SchedulerConfig,
    frame_us: i64,
    trace: bool,
) {
    display.set_driven(true);
    let mut p = Presenter {
        sched: Scheduler::new(cfg),
        tracker: FlipTracker::new(),
        generation: sh.tl().generation,
        clock_restarts: 0,
        last_flip: None,
        shown_pts: sh.tl().start_us,
        av_offset: 0,
        starving: 0,
        refresh_us: cfg.refresh_us.max(1000),
        frame_us,
        trace,
        silent_since: None,
        errors: 0,
        sub_cue: None,
    };
    // the modeset's flip first, so the first frame finds the display free; when it came
    // long ago (the settle), a vblank event instead: either is the first point of the grid
    // the audio's start is placed on, within a refresh
    if let Err(e) = display
        .idle_refresh()
        .and_then(|()| track(&sh, &display, &mut p, Duration::from_millis(200)))
    {
        log!("waiting for the modeset's flip: {e}");
    }
    // the modeset put the first frame up: the next waits for its time
    p.sched.shown_outside();
    let mut published = Instant::now();
    while !sh.stopped() {
        match present_step(&sh, &display, &mut p) {
            Ok(()) => p.errors = 0,
            Err(e) => {
                p.errors += 1;
                log!("display error {} in a row: {e}", p.errors);
                if p.errors >= DISPLAY_ERRORS {
                    sh.fail(Failure::new(
                        FailureKind::Display,
                        display_errno(&e),
                        format!("the display failed {} times in a row: {e}", p.errors),
                    ));
                    break;
                }
                thread::sleep(Duration::from_micros(p.refresh_us as u64));
            }
        }
        if p.silent_since.is_some_and(|t| t.elapsed() > NO_EVENTS) {
            sh.fail(Failure::new(
                FailureKind::Display,
                None,
                format!("no flip or vblank event for {} s", NO_EVENTS.as_secs()),
            ));
            break;
        }
        if published.elapsed() >= Duration::from_millis(200) {
            publish(&sh, &display, &p);
            published = Instant::now();
        }
    }
    publish(&sh, &display, &p);
    display.set_driven(false);
    let c = p.sched.counters;
    log!(
        "presenter done: {} shown, {} dropped ({} in jumps), {} repeated, {} late",
        c.shown,
        c.dropped + c.dropped_resync,
        c.dropped_resync,
        c.repeated,
        p.tracker.late
    );
}

fn publish<P>(sh: &Shared<P>, display: &Display, p: &Presenter) {
    let tl = sh.tl();
    let now = display.now_us();
    let pos = tl
        .clock
        .position_at(now)
        .or(p.shown_pts)
        .unwrap_or(sh.start_us)
        - sh.start_us;
    let c = p.sched.counters;
    let mut st = lock(&sh.status);
    st.position = Duration::from_micros(pos.max(0) as u64);
    // reported with the position: when it was taken, and whether the clock ran then
    st.position_at = Some(Duration::from_micros(now.max(0) as u64));
    st.advancing = tl.clock.media_time_at(now).is_some();
    st.av_offset_micros = p.av_offset;
    st.counters = Counters {
        shown: c.shown,
        // the status counts the jumps' frames in `dropped` too (status.rs)
        dropped: c.dropped + c.dropped_resync + sh.late_drops.load(Ordering::Relaxed),
        dropped_decoding: sh.late_drops.load(Ordering::Relaxed),
        repeated: c.repeated,
        late: p.tracker.late,
        audio_underruns: sh.underruns.load(Ordering::Relaxed),
        dropped_in_jumps: c.dropped_resync,
        corrupt: sh.corrupt.load(Ordering::Relaxed),
        decode_errors: sh.decode_errors.load(Ordering::Relaxed),
    };
}

fn present_step<P>(
    sh: &Shared<P>,
    display: &Display,
    p: &mut Presenter,
) -> Result<(), DisplayError> {
    let tl = sh.tl();
    if tl.generation != p.generation {
        p.sched.reset();
        p.tracker.reset();
        p.generation = tl.generation;
        p.shown_pts = None;
        p.last_flip = None;
        p.clock_restarts = tl.clock_restarts;
    }
    if tl.clock_restarts != p.clock_restarts {
        // the audio took its clock back: what was measured against it says nothing now
        p.sched.reset();
        p.clock_restarts = tl.clock_restarts;
    }
    let wait = Duration::from_micros((p.refresh_us * 3) as u64);
    if tl.start_us.is_none() {
        // after a seek: the generation's first frame goes up as soon as it is decoded
        let generation = p.generation;
        let mut stale = Vec::new();
        let first = sh.frames.with(|q| first_of(q, generation, &mut stale));
        // released outside the queue's lock: their buffers go back to the decoder
        drop(stale);
        match first {
            Some(FrameItem::Frame {
                pts_us, decoded, ..
            }) => {
                display.wait_event(wait)?;
                subtitle_for(sh, display, p, pts_us)?;
                if let Some(back) = display.present(decoded.frame)? {
                    log!("the display is busy: the first frame waits a refresh");
                    requeue(sh, generation, pts_us, back);
                    display.idle_refresh()?;
                    return track(sh, display, p, wait);
                }
                p.shown_pts = Some(pts_us);
                p.sched.shown_outside();
                sh.update_for(generation, |t| t.start_us = Some(pts_us));
                log!(
                    "generation {generation}: first frame up at {}",
                    ms(pts_us - sh.start_us)
                );
                track(sh, display, p, wait)?;
            }
            _ => {
                display.wait_event(Duration::from_millis(5))?;
                thread::sleep(Duration::from_millis(2));
            }
        }
        return Ok(());
    }
    if tl.priming {
        // a vblank event each refresh meanwhile: the clock that starts next is placed on the
        // vblanks as they are now
        display.idle_refresh()?;
        return track(sh, display, p, wait);
    }

    // the refresh this commit will land on, and the media time at it
    let now = display.now_us();
    let mut at = p.last_flip.map_or(now + p.refresh_us, |t| t + p.refresh_us);
    while at < now {
        at += p.refresh_us;
    }
    let clock = tl.clock.media_time_at(at);
    let generation = p.generation;
    let before = p.sched.counters;
    // the decision and what it takes off the queue under one lock: a seek can't empty the
    // queue in between
    let mut stale = Vec::new();
    let step = sh.frames.with(|q| {
        let (queue, end) = queued_for(q, generation, &mut stale);
        if tl.video_ended {
            return None;
        }
        let decision = p.sched.decide(clock, &queue);
        let (dropped, next) = match decision {
            Decision::Show { skip } => take_shown(q, &queue, skip, &mut stale),
            Decision::Keep(_) => (Vec::new(), None),
        };
        Some((decision, end, dropped, next))
    });
    // the stale and skipped frames, released outside the queue's lock
    drop(stale);
    let Some((decision, end_next, dropped, next)) = step else {
        // the last frame stays up while the audio plays out; nothing to decide or count
        frame_stays(sh, display, p)?;
        return track(sh, display, p, wait);
    };
    match decision {
        Decision::Show { .. } => {
            if !dropped.is_empty() {
                let jump = p.sched.counters.dropped_resync > before.dropped_resync;
                log!(
                    "dropped {} frame(s) [{}]: behind the clock by {} (smoothed {}){}",
                    dropped.len(),
                    dropped
                        .iter()
                        .map(|t| ms(t - sh.start_us))
                        .collect::<Vec<_>>()
                        .join(", "),
                    ms(-p.sched.last_error_us().unwrap_or(0)),
                    ms(-p.sched.smoothed_error_us().unwrap_or(0)),
                    if jump { ", a jump after a stall" } else { "" }
                );
            }
            if let Some(FrameItem::Frame {
                pts_us, decoded, ..
            }) = next
            {
                if p.starving > 0 {
                    log!("frames again after {} refreshes without one", p.starving);
                    p.starving = 0;
                }
                subtitle_for(sh, display, p, pts_us)?;
                if let Some(back) = display.present(decoded.frame)? {
                    // not this refresh: the frame goes up at the next one, counted late
                    p.sched.not_shown();
                    p.tracker.late += 1;
                    log!(
                        "late: frame {} waits a refresh, the display is busy",
                        ms(pts_us - sh.start_us)
                    );
                    requeue(sh, generation, pts_us, back);
                    display.idle_refresh()?;
                    return track(sh, display, p, wait);
                }
                p.tracker.arm();
                p.shown_pts = Some(pts_us);
                if let Some(c) = clock {
                    p.av_offset = c - pts_us;
                }
                if p.trace {
                    log!(
                        "frame {} for refresh at {}, clock {}",
                        ms(pts_us - sh.start_us),
                        at,
                        clock.map(ms).unwrap_or_default()
                    );
                }
            }
        }
        Decision::Keep(reason) => {
            match reason {
                KeepReason::Correction => log!(
                    "repeated frame {}: ahead of the clock by {} (smoothed {})",
                    p.shown_pts.map(|t| ms(t - sh.start_us)).unwrap_or_default(),
                    ms(p.sched.last_error_us().unwrap_or(0)),
                    ms(p.sched.smoothed_error_us().unwrap_or(0))
                ),
                KeepReason::Empty if end_next => {
                    let shown_out = match (clock, p.shown_pts) {
                        (Some(c), Some(s)) => c >= s + p.frame_us,
                        _ => true,
                    };
                    if shown_out && !tl.video_ended {
                        log!(
                            "video ended at {}",
                            p.shown_pts.map(|t| ms(t - sh.start_us)).unwrap_or_default()
                        );
                        sh.update_for(generation, |t| t.video_ended = true);
                    }
                }
                KeepReason::Empty => {
                    if p.starving == 0 && clock.is_some() {
                        log!("no decoded frame ready: the decoder is behind");
                    }
                    p.starving += 1;
                }
                _ => {}
            }
            frame_stays(sh, display, p)?;
        }
    }
    track(sh, display, p, wait)
}

/// A refresh without a new frame. The subtitle for the frame on screen may have changed all
/// the same (a track picked while paused, a picture read late): it goes up now.
fn frame_stays<P>(
    sh: &Shared<P>,
    display: &Display,
    p: &mut Presenter,
) -> Result<(), DisplayError> {
    if let Some(pts) = p.shown_pts {
        subtitle_for(sh, display, p, pts)?;
    }
    display.idle_refresh()?;
    Ok(())
}

/// The idle fill that brings a PCM holding `queued` frames back to `want` at least, in whole
/// idle units of `unit` frames (none when it holds enough). Rounded up: rounded down, a unit of
/// 20 ms (a burst of empty MAT frames) let the level sag a unit below `want` before the next
/// was written, and a thread held up longer than what was left ran the PCM dry.
pub(crate) fn idle_top_up(queued: u64, want: u64, unit: u64) -> u64 {
    let unit = unit.max(1);
    want.saturating_sub(queued).div_ceil(unit) * unit
}

/// Moves the frames of generations older than `generation` (a seek made them stale) from the
/// front of the frame queue into `stale`, for the caller to drop once the queue's lock is
/// released. A newer generation's (a seek made after the presenter read the timeline) stay
/// for the step that knows it.
fn take_stale(q: &mut VecDeque<FrameItem>, generation: u64, stale: &mut Vec<FrameItem>) {
    while q.front().is_some_and(|f| f.generation() < generation) {
        stale.extend(q.pop_front());
    }
}

/// `generation`'s first frame, taken off the front of `q` ([`take_stale`] first); none while
/// the front is a newer generation's or nothing is there.
fn first_of(
    q: &mut VecDeque<FrameItem>,
    generation: u64,
    stale: &mut Vec<FrameItem>,
) -> Option<FrameItem> {
    take_stale(q, generation, stale);
    match q.front() {
        Some(FrameItem::Frame { generation: g, .. }) if *g == generation => q.pop_front(),
        _ => None,
    }
}

/// The frame queue as the presenter of `generation` sees it ([`take_stale`] first): the
/// times of that generation's frames at its front, and whether its end follows them. A
/// newer generation's item ends the list as the end does, without being it.
fn queued_for(
    q: &mut VecDeque<FrameItem>,
    generation: u64,
    stale: &mut Vec<FrameItem>,
) -> (Vec<i64>, bool) {
    take_stale(q, generation, stale);
    let mut pts = Vec::with_capacity(q.len());
    for f in q.iter() {
        match f {
            FrameItem::Frame {
                generation: g,
                pts_us,
                ..
            } if *g == generation => pts.push(*pts_us),
            FrameItem::End { generation: g } if *g == generation => return (pts, true),
            _ => break,
        }
    }
    (pts, false)
}

/// Takes what `Show { skip }` chose off the front of `q`, which [`queued_for`] just listed
/// as `queue` under the same lock: the times of the `skip` frames passed over (the frames
/// themselves into `skipped`, to drop outside the lock), and the frame to show.
fn take_shown(
    q: &mut VecDeque<FrameItem>,
    queue: &[i64],
    skip: usize,
    skipped: &mut Vec<FrameItem>,
) -> (Vec<i64>, Option<FrameItem>) {
    let n = skip.min(queue.len());
    skipped.extend(q.drain(..n));
    let next = if n < queue.len() { q.pop_front() } else { None };
    (queue[..n].to_vec(), next)
}

/// Puts the subtitle picture for the frame at `pts` on the plane with the frame's commit,
/// when it differs from the one there.
fn subtitle_for<P>(
    sh: &Shared<P>,
    display: &Display,
    p: &mut Presenter,
    pts: i64,
) -> Result<(), DisplayError> {
    let now = sh.cues.for_frame(pts, p.generation);
    let id = now.as_ref().map(|(id, _)| *id);
    if id == p.sub_cue {
        return Ok(());
    }
    if p.trace {
        log!(
            "subtitle cue {:?} -> {:?} at frame {}",
            p.sub_cue,
            id,
            ms(pts - sh.start_us)
        );
    }
    p.sub_cue = id;
    display.show_subtitle(now.map(|(_, b)| b))
}

/// Waits for the display's next event: the refresh it came at is the presenter's, and the
/// grid every clock that (re)starts is placed on ([`Shared::grid`]).
fn track<P>(
    sh: &Shared<P>,
    display: &Display,
    p: &mut Presenter,
    wait: Duration,
) -> Result<(), DisplayError> {
    match display.wait_event(wait)? {
        Some(ev) => {
            let missed = p.tracker.on_event(ev.sequence, ev.time_us, ev.new_frame);
            if missed > 0 && ev.new_frame {
                log!(
                    "late: frame {} went up {missed} refresh(es) late (vblank {})",
                    p.shown_pts.map(ms).unwrap_or_default(),
                    ev.sequence
                );
            }
            p.last_flip = Some(ev.time_us);
            p.silent_since = None;
            *lock(&sh.grid) = Some(VblankGrid {
                at_us: ev.time_us,
                period_us: p.refresh_us,
            });
            if let Some(pts) = p.shown_pts {
                *lock(&sh.anchor) = Some((p.generation, pts));
            }
        }
        None => {
            log!("no flip or vblank event within {} ms", wait.as_millis());
            p.last_flip = None;
            p.silent_since.get_or_insert_with(Instant::now);
        }
    }
    Ok(())
}

/// Puts a frame the display couldn't take back at the front of the queue.
fn requeue<P>(
    sh: &Shared<P>,
    generation: u64,
    pts_us: i64,
    frame: Box<dyn tern_display::PrimeFrame>,
) {
    sh.frames.with(|q| {
        q.push_front(FrameItem::Frame {
            generation,
            pts_us,
            decoded: Decoded {
                frame,
                pts_us: Some(pts_us),
                corrupt: false,
                mastering: None,
                light: None,
                interlaced: false,
                deinterlaced: false,
            },
        })
    });
}

#[cfg(test)]
mod tests {
    //! The generation rules at the queues: a thread drops only what is older than its own
    //! generation, and leaves a newer generation's items (a seek made after it read the
    //! timeline) for the step that knows it.

    use super::*;
    use tern_display::{PrimeDesc, PrimeFrame};

    struct Frame(PrimeDesc);

    impl PrimeFrame for Frame {
        fn desc(&self) -> &PrimeDesc {
            &self.0
        }
    }

    fn frame(generation: u64, pts_us: i64) -> FrameItem {
        FrameItem::Frame {
            generation,
            pts_us,
            decoded: Decoded {
                frame: Box::new(Frame(PrimeDesc::default())),
                pts_us: Some(pts_us),
                corrupt: false,
                mastering: None,
                light: None,
                interlaced: false,
                deinterlaced: false,
            },
        }
    }

    /// The queue as (generation, pts), `None` for an end.
    fn listed(q: &VecDeque<FrameItem>) -> Vec<(u64, Option<i64>)> {
        q.iter()
            .map(|f| match f {
                FrameItem::Frame {
                    generation, pts_us, ..
                } => (*generation, Some(*pts_us)),
                FrameItem::End { generation } => (*generation, None),
            })
            .collect()
    }

    fn pts(f: Option<FrameItem>) -> Option<(u64, i64)> {
        match f {
            Some(FrameItem::Frame {
                generation, pts_us, ..
            }) => Some((generation, pts_us)),
            _ => None,
        }
    }

    /// The presenter of generation 1 in a step begun before the seek to generation 2:
    /// generation 0's frames are stale, 2's wait for the step that knows it.
    #[test]
    fn the_presenter_drops_older_generations_and_leaves_newer_ones() {
        let mut q: VecDeque<FrameItem> = [
            frame(0, 900),
            FrameItem::End { generation: 0 },
            frame(1, 100),
            frame(1, 140),
            frame(2, 5000),
            frame(2, 5040),
        ]
        .into();
        let mut out = Vec::new();
        let (queue, end) = queued_for(&mut q, 1, &mut out);
        assert_eq!((queue.as_slice(), end), (&[100, 140][..], false));
        assert_eq!(
            listed(&out.drain(..).collect()),
            [(0, Some(900)), (0, None)]
        );
        let (dropped, next) = take_shown(&mut q, &queue, 1, &mut out);
        assert_eq!((dropped, pts(next)), (vec![100], Some((1, 140))));
        assert_eq!(listed(&out.drain(..).collect()), [(1, Some(100))]);
        assert_eq!(listed(&q), [(2, Some(5000)), (2, Some(5040))]);
        let (queue, end) = queued_for(&mut q, 1, &mut out);
        assert_eq!((queue.len(), end), (0, false), "generation 2's are not 1's");
        assert_eq!(
            pts(first_of(&mut q, 1, &mut out)),
            None,
            "nor its first frame"
        );
        assert_eq!((listed(&q).len(), out.len()), (2, 0), "and they stay");
        // the step that knows generation 2
        assert_eq!(pts(first_of(&mut q, 2, &mut out)), Some((2, 5000)));
        let (queue, _) = queued_for(&mut q, 2, &mut out);
        assert_eq!(queue, [5040]);
    }

    /// A generation's end ends its list; an older one's goes with its frames.
    #[test]
    fn the_presenter_sees_its_own_generations_end() {
        let mut q: VecDeque<FrameItem> = [
            FrameItem::End { generation: 0 },
            frame(1, 100),
            FrameItem::End { generation: 1 },
            frame(2, 7000),
        ]
        .into();
        assert_eq!(queued_for(&mut q, 1, &mut Vec::new()), (vec![100], true));
        assert_eq!(listed(&q)[0], (1, Some(100)));
    }

    fn packet(generation: u64, pts_us: i64) -> Item<i64> {
        Item::Packet {
            generation,
            meta: PacketMeta {
                stream: 1,
                pts_us: Some(pts_us),
                duration_us: 32_000,
                key: true,
                size: 100,
            },
            pkt: pts_us,
        }
    }

    fn got(p: Pop<Item<i64>>) -> Option<(u64, i64)> {
        match p {
            Pop::Item(Item::Packet {
                generation, pkt, ..
            }) => Some((generation, pkt)),
            Pop::Item(Item::End { generation }) => Some((generation, -1)),
            Pop::Empty | Pop::Closed => None,
        }
    }

    /// The audio thread of generation 1 in a step begun before the seek to generation 2: an
    /// older packet comes out (it drops it), a newer one stays for generation 2's run.
    #[test]
    fn the_audio_thread_leaves_a_newer_generations_packets() {
        let q = Queue::new(8);
        for item in [
            packet(0, 900_000),
            packet(2, 5_000_000),
            packet(2, 5_032_000),
        ] {
            assert!(q.push(item, Duration::ZERO).is_ok());
        }
        let none = Duration::ZERO;
        assert_eq!(got(pop_for(&q, 1, none)), Some((0, 900_000)));
        assert_eq!(got(pop_for(&q, 1, none)), None);
        assert_eq!(got(pop_for(&q, 1, none)), None, "again: it stays");
        assert_eq!(got(pop_for(&q, 2, none)), Some((2, 5_000_000)));
        assert_eq!(got(pop_for(&q, 2, none)), Some((2, 5_032_000)));
    }

    /// What a thread found for an old position (the audio ran out, the video ended) doesn't
    /// mark the timeline a seek has made since; its own generation's does.
    #[test]
    fn a_stale_step_leaves_the_new_timeline_alone() {
        let sh: Shared<i64> = Shared {
            bell: Bell::new(mpsc::sync_channel(1).0),
            stop: AtomicBool::new(false),
            generation: AtomicU64::new(2),
            tl: Mutex::new(Timeline {
                generation: 2,
                priming: true,
                ..Timeline::default()
            }),
            video_q: Queue::new(1),
            audio_q: Queue::new(1),
            frames: Queue::new(1),
            seek_req: Mutex::new(None),
            failure: Mutex::new(None),
            events: mpsc::channel().0,
            corrupt: AtomicU64::new(0),
            decode_errors: AtomicU64::new(0),
            late_drops: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            status: Arc::new(Mutex::new(PlayerStatus::default())),
            has_audio: AtomicBool::new(true),
            audio_drop: AtomicBool::new(false),
            start_us: 0,
            cues: Arc::new(Cues::default()),
            sub_req: Mutex::new(None),
            sub_new: Mutex::new(Vec::new()),
            audio_req: Mutex::new(None),
            audio_stop: AtomicBool::new(false),
            audio_release: AtomicBool::new(false),
            played_at_us: AtomicI64::new(0),
            output_set: AtomicBool::new(false),
            subs_waiting: AtomicBool::new(false),
            grid: Mutex::new(None),
            anchor: Mutex::new(None),
        };
        sh.update_for(1, |t| {
            t.video_ended = true;
            t.audio_ended = true;
        });
        let t = sh.tl();
        assert!(!t.video_ended && !t.audio_ended);
        sh.update_for(2, |t| t.video_ended = true);
        assert!(sh.tl().video_ended);
    }
}
