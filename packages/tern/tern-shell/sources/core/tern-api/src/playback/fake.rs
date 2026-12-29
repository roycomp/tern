// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The core's playback sessions as a UI's tests see them: the session rules (the module
//! above), with a player that plays nothing. A request is answered as the core answers it
//! (`Opening`, a replaced session's end, a stop's end, a refusal at once; what the player does
//! once it has the file); the test moves the player's clock ([`FakeSessions::advance`]: the
//! file opens after [`OPEN_TIME`], or fails if its name says "fail"; the position and the
//! counters run; the end ends) or says what the player did: the file opened
//! ([`FakeSessions::started`]), played to its end ([`FakeSessions::finished`]), failed
//! ([`FakeSessions::failed`]) or went on without something ([`FakeSessions::fallback`]); and
//! what the core's policies meet: the TV's standby ([`FakeSessions::tv_standby`], which stops
//! the current file, the core's default) and a TV that no longer takes the file's mode
//! ([`FakeSessions::mode_gone`]). `tern-host`'s tests hold it to the core: the same requests
//! and the same player give the same events.
//!
//! The file is made up from its name, plausibly: an HDR10 4K film with TrueHD Atmos passed
//! through when the name says "2160", "HDR" or "4K" ([`sample_media`] and the rest), a 1080p
//! SDR one, decoded in software, with a few audio and subtitle tracks to choose from,
//! otherwise; 13 chapters ten minutes apart, the seventh titled. A test sets the counters it
//! wants ([`FakeSessions::set_counters`]).
//!
//! Its one simplification: the player is never busy and never gone, so it refuses only
//! [`Refusal::NotCurrent`], [`Refusal::InUse`] and the track refusals (and a `Stop`, which the
//! core keeps until a busy player takes it, ends the session at once), and an `Open` with
//! [`Refusal::NoPlayer`] after [`FakeSessions::left_behind`] (the core restarting) or
//! [`FakeSessions::going_down`] (a reboot or a shutdown asked); and it
//! answers a request at once where the core's player answers it when it gets to it (the same
//! events, in the same order).

use std::path::Path;
use std::time::Duration;

use super::status::{
    Chapter, Conversion, Counters, Decoding, Dynamic, Eotf, HdrMetadata, Media, ModeMatch,
    Monotonic, Output, OutputMode, PixelEncoding, PlayState, Progress, RateMatch, Rational,
    SizeMatch, SoftwareDecoding, Threading, VideoStream,
};
use super::tracks::{
    AudioState, AudioTrack, Bitstream, ChosenBy, Delivery, ForcedTrack, Layout, NotDecoded,
    Playable, SubtitleMode, SubtitleOrigin, SubtitleSelection, SubtitleState, SubtitleTrack,
    TrackFlags, TrackId,
};
use super::{ChapterStep, FailureKind};
use super::{End, Failure, Fallback, PlaybackEvent, PlaybackRequest, Refusal, SessionId};
use crate::subtitles::{Content, Language};

/// How long the fake player takes to open a file.
pub const OPEN_TIME: Duration = Duration::from_millis(400);
/// The length of every file it plays.
pub const DEFAULT_DURATION: Duration = Duration::from_secs(2 * 3600 + 11 * 60 + 7);
/// A chapter step backwards within this much of a chapter's start goes to the one before (the
/// core's rule).
const RESTART_WINDOW: Duration = Duration::from_secs(5);
/// A position this much before a chapter's start counts as in it (the core's rule).
const SLACK: Duration = Duration::from_millis(500);
/// The seek of a chapter step in a file with fewer than two chapters.
const NO_CHAPTERS_SEEK: Duration = Duration::from_secs(5 * 60);

/// Where the current session stands, as its events said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Opening,
    Playing,
    Paused,
}

/// The file the fake player has open, once it has opened it.
#[derive(Clone, Debug)]
struct File {
    media: Media,
    audio: AudioState,
    subtitles: SubtitleState,
    position: Duration,
    counters: Counters,
    av_offset_micros: i64,
}

#[derive(Clone, Debug)]
struct Current {
    session: SessionId,
    phase: Phase,
    /// The file's name, which the made-up file is made from.
    name: String,
    /// How long it has been opening.
    opening_for: Duration,
    /// Set once the file has opened.
    file: Option<File>,
    /// Requests asked while the file opened, carried out once it has.
    waiting: Vec<PlaybackRequest>,
}

/// The sessions, by the core's rules: see the module's comment.
#[derive(Clone, Debug, Default)]
pub struct FakeSessions {
    current: Option<Current>,
    /// A file's thread was left behind (the core restarts the program), or the box is going
    /// down: the core opens nothing more.
    restarting: bool,
    /// A reboot or a shutdown is asked: the core opens nothing more, unless it is refused.
    going_down: bool,
    /// The fake's `CLOCK_MONOTONIC`, moved by [`FakeSessions::advance`] and set by
    /// [`FakeSessions::set_clock`]: what [`Progress::at`] says (the fake's position is always
    /// taken now).
    clock: Duration,
}

impl FakeSessions {
    pub fn new() -> FakeSessions {
        FakeSessions::default()
    }

    /// The session current now, if any.
    pub fn current(&self) -> Option<SessionId> {
        self.current.as_ref().map(|c| c.session)
    }

    /// Whether the current session plays (started, not paused).
    pub fn playing(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|c| c.phase == Phase::Playing)
    }

    /// The current session's progress, as a [`PlaybackRequest::Progress`] is answered.
    pub fn progress(&self) -> Option<Progress> {
        let c = self.current.as_ref()?;
        let state = match c.phase {
            Phase::Opening => PlayState::Opening,
            Phase::Playing => PlayState::Playing,
            Phase::Paused => PlayState::Paused,
        };
        let at = Monotonic::from_duration(self.clock);
        let Some(f) = &c.file else {
            return Some(Progress {
                state,
                position: Duration::ZERO,
                at,
                advancing: false,
                chapter: None,
                counters: Counters::default(),
                av_offset_micros: 0,
            });
        };
        Some(Progress {
            state,
            position: f.position,
            at,
            // the fake never seeks for long nor stalls: it moves while it plays
            advancing: c.phase == Phase::Playing,
            chapter: chapter_at(&f.media.chapters, f.position).and_then(|c| u32::try_from(c).ok()),
            counters: f.counters,
            av_offset_micros: f.av_offset_micros,
        })
    }

    /// The fake's clock, as [`Progress::at`] reads it.
    pub fn clock(&self) -> Monotonic {
        Monotonic::from_duration(self.clock)
    }

    /// Sets the fake's clock to `now` without moving the player (a test lines it up with its
    /// own clock); [`FakeSessions::advance`] moves both.
    pub fn set_clock(&mut self, now: Monotonic) {
        self.clock = now.as_duration();
    }

    /// Sets the current file's counters (once it has opened), as a test wants them shown.
    pub fn set_counters(&mut self, set: impl FnOnce(&mut Counters)) {
        if let Some(f) = self.current.as_mut().and_then(|c| c.file.as_mut()) {
            set(&mut f.counters);
        }
    }

    /// Sets the current file's A/V offset (once it has opened).
    pub fn set_av_offset(&mut self, micros: i64) {
        if let Some(f) = self.current.as_mut().and_then(|c| c.file.as_mut()) {
            f.av_offset_micros = micros;
        }
    }

    /// The player's clock moves on by `dt`: an opening file opens once it has opened for
    /// [`OPEN_TIME`] (or fails, if its name says "fail": a video format the player can't
    /// play), a playing file's position and counters run, and it ends at its end.
    pub fn advance(&mut self, dt: Duration) -> Vec<PlaybackEvent> {
        self.clock += dt;
        let Some(current) = self.current.as_mut() else {
            return Vec::new();
        };
        match (current.phase, current.file.as_mut()) {
            (Phase::Opening, _) => {
                current.opening_for += dt;
                if current.opening_for < OPEN_TIME {
                    return Vec::new();
                }
                if current.name.to_ascii_lowercase().contains("fail") {
                    return self.failed(Failure {
                        kind: FailureKind::VideoUnsupported,
                        errno: None,
                    });
                }
                self.started()
            }
            (Phase::Playing, Some(f)) => {
                let end = f.media.duration.unwrap_or(DEFAULT_DURATION);
                let position = (f.position + dt).min(end);
                let rate = f
                    .media
                    .video
                    .frame_rate
                    .map_or(24.0, |r| r.num() as f64 / r.den() as f64);
                let frames = |d: Duration| (d.as_secs_f64() * rate) as u64;
                f.counters.shown += frames(position).saturating_sub(frames(f.position));
                f.position = position;
                if position >= end {
                    return self.finished();
                }
                Vec::new()
            }
            (Phase::Playing | Phase::Paused, _) => Vec::new(),
        }
    }

    /// A UI's request, answered as the core answers it.
    pub fn request(&mut self, r: &PlaybackRequest) -> Vec<PlaybackEvent> {
        let session = r.session();
        let refused = |refusal| {
            vec![PlaybackEvent::Refused {
                request: r.clone(),
                refusal,
            }]
        };
        match r {
            PlaybackRequest::Open { path, .. } => {
                if self.current() == Some(session) {
                    return refused(Refusal::InUse);
                }
                if self.restarting || self.going_down {
                    return refused(Refusal::NoPlayer);
                }
                let mut out = self.end(End::Replaced);
                self.current = Some(Current {
                    session,
                    phase: Phase::Opening,
                    name: file_name(path),
                    opening_for: Duration::ZERO,
                    file: None,
                    waiting: Vec::new(),
                });
                out.push(PlaybackEvent::Opening { session });
                out
            }
            PlaybackRequest::Progress { .. } => {
                if self.current() != Some(session) {
                    return refused(Refusal::NotCurrent);
                }
                match self.progress() {
                    Some(progress) => vec![PlaybackEvent::Progress { session, progress }],
                    None => Vec::new(),
                }
            }
            PlaybackRequest::Play { .. }
            | PlaybackRequest::Pause { .. }
            | PlaybackRequest::SeekBy { .. }
            | PlaybackRequest::Chapter { .. }
            | PlaybackRequest::Stop { .. }
            | PlaybackRequest::CycleSubtitles { .. }
            | PlaybackRequest::CycleAudio { .. }
            | PlaybackRequest::SelectAudio { .. }
            | PlaybackRequest::SelectSubtitles { .. }
            | PlaybackRequest::SetSubtitles { .. } => {
                let Some(current) = self.current.as_mut().filter(|c| c.session == session) else {
                    return refused(Refusal::NotCurrent);
                };
                if let PlaybackRequest::Stop { .. } = r {
                    return self.end(End::Stopped);
                }
                if current.phase == Phase::Opening {
                    current.waiting.push(r.clone());
                    return Vec::new();
                }
                self.carry_out(r)
            }
        }
    }

    /// What the player does with a request for the current session, which has started.
    fn carry_out(&mut self, r: &PlaybackRequest) -> Vec<PlaybackEvent> {
        let Some(current) = self.current.as_mut() else {
            return Vec::new();
        };
        let session = current.session;
        let Some(f) = current.file.as_mut() else {
            return Vec::new();
        };
        let refused = |refusal| {
            vec![PlaybackEvent::Refused {
                request: r.clone(),
                refusal,
            }]
        };
        let end = f.media.duration.unwrap_or(DEFAULT_DURATION);
        let seeked = vec![
            PlaybackEvent::Seeking { session },
            PlaybackEvent::Seeked { session },
        ];
        match r {
            PlaybackRequest::Play { .. } => {
                current.phase = Phase::Playing;
                vec![PlaybackEvent::Resumed { session }]
            }
            PlaybackRequest::Pause { .. } => {
                current.phase = Phase::Paused;
                vec![PlaybackEvent::Paused { session }]
            }
            PlaybackRequest::SeekBy { millis, .. } => {
                let by = Duration::from_millis(millis.unsigned_abs());
                f.position = if *millis < 0 {
                    f.position.saturating_sub(by)
                } else {
                    (f.position + by).min(end)
                };
                seeked
            }
            PlaybackRequest::Chapter { step, .. } => {
                if let Some(to) = chapter_step(&f.media, f.position, *step, end) {
                    f.position = to.min(end);
                }
                seeked
            }
            PlaybackRequest::CycleAudio { .. } => {
                let playable: Vec<&AudioTrack> = f
                    .media
                    .audio
                    .iter()
                    .filter(|t| !matches!(t.playable, Playable::No { .. }))
                    .collect();
                let at = playable.iter().position(|t| Some(t.id) == f.audio.track);
                let next = at.map_or(0, |i| i + 1) % playable.len().max(1);
                if let Some(t) = playable.get(next) {
                    f.audio = audio_state(t, ChosenBy::Request);
                } else {
                    f.audio.chosen_by = ChosenBy::Request;
                }
                vec![PlaybackEvent::Audio {
                    session,
                    audio: f.audio,
                }]
            }
            PlaybackRequest::SelectAudio { track, .. } => {
                match f.media.audio.iter().find(|t| t.id == *track) {
                    None => refused(Refusal::NoSuchTrack),
                    Some(t) if matches!(t.playable, Playable::No { .. }) => {
                        refused(Refusal::NotPlayable)
                    }
                    Some(t) => {
                        f.audio = audio_state(t, ChosenBy::Request);
                        vec![PlaybackEvent::Audio {
                            session,
                            audio: f.audio,
                        }]
                    }
                }
            }
            PlaybackRequest::CycleSubtitles { .. } => {
                let shown: Vec<TrackId> = f
                    .media
                    .subtitles
                    .iter()
                    .filter(|t| t.playable)
                    .map(|t| t.id)
                    .collect();
                let selection = match f.subtitles.selection {
                    SubtitleSelection::Off => forced(&f.media.subtitles),
                    SubtitleSelection::Forced(_) => shown
                        .first()
                        .map_or(SubtitleSelection::Off, |&t| SubtitleSelection::Track(t)),
                    SubtitleSelection::Track(t) => shown
                        .iter()
                        .position(|&s| s == t)
                        .and_then(|i| shown.get(i + 1))
                        .map_or(SubtitleSelection::Off, |&t| SubtitleSelection::Track(t)),
                };
                f.subtitles = subtitle_state(selection, ChosenBy::Request);
                vec![PlaybackEvent::Subtitles {
                    session,
                    subtitles: f.subtitles,
                }]
            }
            PlaybackRequest::SelectSubtitles { track, .. } => {
                match f.media.subtitles.iter().find(|t| t.id == *track) {
                    None => refused(Refusal::NoSuchTrack),
                    Some(t) if !t.playable => refused(Refusal::NotPlayable),
                    Some(t) => {
                        f.subtitles =
                            subtitle_state(SubtitleSelection::Track(t.id), ChosenBy::Request);
                        vec![PlaybackEvent::Subtitles {
                            session,
                            subtitles: f.subtitles,
                        }]
                    }
                }
            }
            PlaybackRequest::SetSubtitles { mode, .. } => {
                let selection = match mode {
                    SubtitleMode::Off => SubtitleSelection::Off,
                    SubtitleMode::ForcedOnly => forced(&f.media.subtitles),
                    SubtitleMode::On => f
                        .media
                        .subtitles
                        .iter()
                        .find(|t| t.playable && !t.flags.forced)
                        .map_or(SubtitleSelection::Off, |t| SubtitleSelection::Track(t.id)),
                };
                f.subtitles = subtitle_state(selection, ChosenBy::Request);
                vec![PlaybackEvent::Subtitles {
                    session,
                    subtitles: f.subtitles,
                }]
            }
            // not carried out here: an open is a session's start, a stop its end; progress is
            // answered at once, also while the file opens
            PlaybackRequest::Open { .. }
            | PlaybackRequest::Stop { .. }
            | PlaybackRequest::Progress { .. } => Vec::new(),
        }
    }

    /// A subtitle got online for the current session's file, its track made and shown as the
    /// core does it: the list with it, then what shows. Its id; none when the session isn't
    /// current or its file hasn't opened.
    pub fn add_subtitles(
        &mut self,
        session: SessionId,
        language: &Language,
        content: Content,
        release: &str,
    ) -> Option<(TrackId, Vec<PlaybackEvent>)> {
        let current = self.current.as_mut().filter(|c| c.session == session)?;
        let f = current.file.as_mut()?;
        let audio = f.media.audio.iter().map(|t| t.id.0);
        let subs = f.media.subtitles.iter().map(|t| t.id.0);
        let id = TrackId(audio.chain(subs).max().unwrap_or(0) + 1);
        f.media.subtitles.push(SubtitleTrack {
            language: language.tag(),
            language_code: Some(language.code.clone()),
            title: release.into(),
            flags: TrackFlags {
                forced: content == Content::ForcedOnly,
                ..TrackFlags::default()
            },
            origin: SubtitleOrigin::Online,
            ..subtitle(id.0, "subrip", false)
        });
        f.subtitles = subtitle_state(SubtitleSelection::Track(id), ChosenBy::Request);
        let events = vec![
            PlaybackEvent::SubtitleTracks {
                session,
                tracks: f.media.subtitles.clone(),
            },
            PlaybackEvent::Subtitles {
                session,
                subtitles: f.subtitles,
            },
        ];
        Some((id, events))
    }

    /// The player has opened the current file: what the file is and how it plays, then
    /// `Started`; then it carries out what was asked meanwhile, in order. Nothing when no file
    /// is opening.
    pub fn started(&mut self) -> Vec<PlaybackEvent> {
        let Some(current) = self.current.as_mut().filter(|c| c.phase == Phase::Opening) else {
            return Vec::new();
        };
        current.phase = Phase::Playing;
        let session = current.session;
        let name = current.name.clone();
        let media = sample_media(&name);
        // the core's default: none (`player.subtitles`)
        let subtitles = subtitle_state(SubtitleSelection::Off, ChosenBy::Core);
        let file = File {
            media,
            audio: sample_audio(&name),
            subtitles,
            position: Duration::ZERO,
            counters: Counters::default(),
            av_offset_micros: 1200,
        };
        let mut out = vec![
            PlaybackEvent::Media {
                session,
                media: Box::new(file.media.clone()),
            },
            PlaybackEvent::Decoding {
                session,
                decoding: sample_decoding(&name),
            },
            PlaybackEvent::Output {
                session,
                output: Box::new(sample_output(&name)),
            },
            PlaybackEvent::Audio {
                session,
                audio: file.audio,
            },
            PlaybackEvent::Subtitles {
                session,
                subtitles: file.subtitles,
            },
            PlaybackEvent::Started { session },
        ];
        current.file = Some(file);
        let waiting = std::mem::take(&mut current.waiting);
        for r in &waiting {
            out.extend(self.carry_out(r));
        }
        out
    }

    /// The current file played to its end.
    pub fn finished(&mut self) -> Vec<PlaybackEvent> {
        self.end(End::Finished)
    }

    /// Opening or playing the current file failed.
    pub fn failed(&mut self, failure: Failure) -> Vec<PlaybackEvent> {
        self.end(End::Failed(failure))
    }

    /// The current file ended (by its end or a failure) with a thread of it stuck and left
    /// behind: its end is `Failed` with [`FailureKind::LeftBehind`], as the core tells it, and
    /// an `Open` after it is refused [`Refusal::NoPlayer`] (the core restarts the program).
    pub fn left_behind(&mut self) -> Vec<PlaybackEvent> {
        self.restarting = true;
        self.failed(Failure {
            kind: FailureKind::LeftBehind,
            errno: None,
        })
    }

    /// A reboot or a shutdown was asked: the current file stops as at a UI's `Stop` (its
    /// session ends [`End::Stopped`]), and an `Open` after it is refused
    /// [`Refusal::NoPlayer`] (the box is going down).
    pub fn going_down(&mut self) -> Vec<PlaybackEvent> {
        self.going_down = true;
        self.end(End::Stopped)
    }

    /// The reboot or shutdown was refused: files open again.
    pub fn staying_up(&mut self) {
        self.going_down = false;
    }

    /// Something failed and the current file goes on without it.
    pub fn fallback(&mut self, fallback: Fallback, errno: Option<i32>) -> Vec<PlaybackEvent> {
        match self.current() {
            Some(session) => vec![PlaybackEvent::Fallback {
                session,
                fallback,
                errno,
            }],
            None => Vec::new(),
        }
    }

    /// The TV went to standby: the core's policy (its default) stops the current file,
    /// playing, paused or opening, and its session ends so. Nothing when none is current.
    pub fn tv_standby(&mut self) -> Vec<PlaybackEvent> {
        self.end(End::TvStandby)
    }

    /// The TV no longer takes the file's mode: the core stops it.
    pub fn mode_gone(&mut self) -> Vec<PlaybackEvent> {
        self.end(End::ModeGone)
    }

    /// The current session ends for `end`; nothing when none is current.
    fn end(&mut self, end: End) -> Vec<PlaybackEvent> {
        match self.current.take() {
            Some(c) => vec![PlaybackEvent::Ended {
                session: c.session,
                end,
            }],
            None => Vec::new(),
        }
    }
}

/// The last part of a path, as the made-up file is made from it.
fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The chapter `position` is in, by the core's rule: none with fewer than two chapters, or
/// before the first.
fn chapter_at(chapters: &[Chapter], position: Duration) -> Option<usize> {
    if chapters.len() < 2 {
        return None;
    }
    let at = position.saturating_add(SLACK);
    chapters.iter().rposition(|c| c.start <= at)
}

/// Where a chapter step goes, by the core's rule: the next chapter's start, this one's (the
/// one before, in this one's first 5 s), the file's start before the first and from its start;
/// nowhere from the last; [`Media::step_without_chapters`] each way with fewer than two
/// chapters, on only while a whole step is left.
fn chapter_step(
    media: &Media,
    position: Duration,
    step: ChapterStep,
    end: Duration,
) -> Option<Duration> {
    let chapters = &media.chapters;
    if chapters.len() < 2 {
        let by = media.step_without_chapters;
        return match step {
            ChapterStep::Next => Some(position + by).filter(|&to| to <= end),
            ChapterStep::Previous => Some(position.saturating_sub(by)),
        };
    }
    let reachable = |i: usize| chapters.get(i).map(|c| c.start).filter(|&s| s <= end);
    let current = chapter_at(chapters, position);
    match (step, current) {
        (ChapterStep::Next, None) => reachable(0),
        (ChapterStep::Next, Some(c)) => reachable(c + 1),
        (ChapterStep::Previous, None) => Some(Duration::ZERO),
        (ChapterStep::Previous, Some(c)) => {
            let into = position.saturating_sub(chapters[c].start);
            if into >= RESTART_WINDOW {
                reachable(c)
            } else if c > 0 {
                reachable(c - 1)
            } else {
                Some(Duration::ZERO)
            }
        }
    }
}

/// Forced only: a track flagged forced, else one whose pictures carry the flag, else none.
fn forced(tracks: &[SubtitleTrack]) -> SubtitleSelection {
    let flagged = tracks.iter().find(|t| t.playable && t.flags.forced);
    let pictures = tracks.iter().find(|t| t.playable && t.forced_pictures);
    SubtitleSelection::Forced(
        flagged
            .map(|t| ForcedTrack {
                track: t.id,
                pictures_only: false,
            })
            .or_else(|| {
                pictures.map(|t| ForcedTrack {
                    track: t.id,
                    pictures_only: true,
                })
            }),
    )
}

fn subtitle_state(selection: SubtitleSelection, chosen_by: ChosenBy) -> SubtitleState {
    SubtitleState {
        selection,
        failed: None,
        chosen_by,
    }
}

/// A track playing as its [`Playable`] says.
fn audio_state(t: &AudioTrack, chosen_by: ChosenBy) -> AudioState {
    let delivery = match t.playable {
        Playable::Passthrough { format, .. } => {
            let hbr = matches!(format, Bitstream::TrueHd | Bitstream::DtsHdMa);
            Some(Delivery::Passthrough {
                format,
                rate: if hbr {
                    192_000
                } else {
                    t.rate.unwrap_or(48_000)
                },
                channels: if hbr { 8 } else { 2 },
                hbr,
            })
        }
        Playable::Decoded { .. } => Some(Delivery::Decoded {
            // a track without a rate isn't decoded (`NotDecoded::NoChannelsOrRate`)
            rate: t.rate.unwrap_or(48_000),
            channels: t.channels.min(2),
            downmix: (t.channels > 2).then_some(super::tracks::Downmix {
                from: t.layout.unwrap_or(Layout { main: 5, lfe: 1 }),
                to: Layout { main: 2, lfe: 0 },
            }),
        }),
        Playable::No { .. } => None,
    };
    AudioState {
        track: delivery.map(|_| t.id),
        delivery,
        failed: None,
        chosen_by,
    }
}

/// Whether the made-up file for `name` is the 4K HDR10 one.
fn uhd(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("2160") || name.contains("hdr") || name.contains("4k")
}

fn track(id: u32, codec: &str, channels: u8, language: &str) -> AudioTrack {
    AudioTrack {
        id: TrackId(id),
        codec: codec.into(),
        bitstream: None,
        atmos: false,
        channels,
        layout: None,
        rate: Some(48_000),
        language: language.into(),
        // the fake's tags are the codes already
        language_code: (!language.is_empty()).then(|| language.into()),
        title: String::new(),
        flags: TrackFlags::default(),
        playable: Playable::Decoded { not_passed: None },
    }
}

fn subtitle(id: u32, codec: &str, pictures: bool) -> SubtitleTrack {
    SubtitleTrack {
        id: TrackId(id),
        codec: codec.into(),
        pictures,
        forced_pictures: false,
        language: "eng".into(),
        language_code: Some("eng".into()),
        title: String::new(),
        flags: TrackFlags::default(),
        origin: SubtitleOrigin::Stream,
        playable: true,
    }
}

/// The made-up file for `name` (the module's comment).
pub fn sample_media(name: &str) -> Media {
    let chapters = (0..13u64)
        .map(|i| Chapter {
            start: Duration::from_secs(i * 600),
            title: if i == 6 {
                "The Long Night".into()
            } else {
                format!("Chapter {:02}", i + 1)
            },
        })
        .collect();
    let film = Rational::new(24_000, 1001);
    if uhd(name) {
        return Media {
            duration: Some(DEFAULT_DURATION),
            video: VideoStream {
                codec: "hevc".into(),
                width: 3840,
                height: 2160,
                bit_depth: 10,
                frame_rate: film,
                dynamic: Dynamic::Hdr10,
                dolby_vision: None,
                colour: sample_colour(true),
            },
            chapters,
            step_without_chapters: NO_CHAPTERS_SEEK,
            audio: vec![AudioTrack {
                bitstream: Some(Bitstream::TrueHd),
                atmos: true,
                layout: Some(Layout { main: 7, lfe: 1 }),
                flags: TrackFlags {
                    default: true,
                    ..TrackFlags::default()
                },
                playable: Playable::Passthrough {
                    format: Bitstream::TrueHd,
                    not_whole: None,
                },
                ..track(1, "truehd", 8, "eng")
            }],
            subtitles: Vec::new(),
        };
    }
    Media {
        duration: Some(DEFAULT_DURATION),
        video: VideoStream {
            codec: "h264".into(),
            width: 1920,
            height: 1080,
            bit_depth: 8,
            frame_rate: film,
            dynamic: Dynamic::Sdr,
            dolby_vision: None,
            colour: sample_colour(false),
        },
        chapters: Vec::new(),
        step_without_chapters: NO_CHAPTERS_SEEK,
        audio: vec![
            AudioTrack {
                bitstream: Some(Bitstream::Ac3),
                layout: Some(Layout { main: 5, lfe: 1 }),
                flags: TrackFlags {
                    default: true,
                    ..TrackFlags::default()
                },
                playable: Playable::Passthrough {
                    format: Bitstream::Ac3,
                    not_whole: None,
                },
                ..track(1, "ac3", 6, "eng")
            },
            AudioTrack {
                title: "Commentary".into(),
                flags: TrackFlags {
                    commentary: true,
                    ..TrackFlags::default()
                },
                layout: Some(Layout { main: 2, lfe: 0 }),
                ..track(2, "aac", 2, "eng")
            },
            AudioTrack {
                rate: None,
                playable: Playable::No {
                    not_passed: None,
                    not_decoded: NotDecoded::NoChannelsOrRate,
                },
                ..track(3, "aac", 0, "")
            },
        ],
        subtitles: vec![
            subtitle(4, "subrip", false),
            SubtitleTrack {
                flags: TrackFlags {
                    forced: true,
                    ..TrackFlags::default()
                },
                forced_pictures: true,
                ..subtitle(5, "hdmv_pgs_subtitle", true)
            },
            SubtitleTrack {
                playable: false,
                ..subtitle(6, "xsub", true)
            },
        ],
    }
}

/// How the made-up file for `name` is decoded: the 4K one in hardware, the other in software.
pub fn sample_decoding(name: &str) -> Decoding {
    if uhd(name) {
        return Decoding::Hardware;
    }
    Decoding::Software(SoftwareDecoding {
        decoder: "h264".into(),
        threads: 4,
        threading: Threading::Frame,
        conversion: Some(Conversion::Copied),
        deinterlacing: false,
    })
}

/// The display as set for the made-up file for `name`: its size at its frame rate exactly.
pub fn sample_output(name: &str) -> Output {
    let hdr = uhd(name);
    let mode = OutputMode {
        width: if hdr { 3840 } else { 1920 },
        height: if hdr { 2160 } else { 1080 },
        refresh: Rational::new(24_000, 1001),
        interlaced: false,
    };
    let dynamic = if hdr { Dynamic::Hdr10 } else { Dynamic::Sdr };
    Output {
        mode,
        asked: mode,
        matched: ModeMatch {
            rate: RateMatch::Exact,
            size: SizeMatch::Ui,
            adjusting: true,
        },
        dynamic,
        asked_dynamic: dynamic,
        max_bpc: Some(if hdr { 12 } else { 8 }),
        colorimetry: Some(if hdr { "BT2020_RGB" } else { "Default" }.into()),
        encoding: Some(PixelEncoding::Rgb),
        metadata: hdr.then_some(HdrMetadata {
            eotf: Eotf::Pq,
            primaries: [(35_400, 14_600), (8_500, 39_850), (6_550, 2_300)],
            white_point: (15_635, 16_450),
            max_luminance: 1000,
            min_luminance: 50,
            max_cll: 1000,
            max_fall: 400,
        }),
        sdr: None,
    }
}

/// The audio the made-up file for `name` plays at its start: its first track, as the core
/// chose it.
pub fn sample_audio(name: &str) -> AudioState {
    let media = sample_media(name);
    match media.audio.first() {
        Some(t) => audio_state(t, ChosenBy::Core),
        None => AudioState {
            track: None,
            delivery: None,
            failed: None,
            chosen_by: ChosenBy::Core,
        },
    }
}

/// The sample files' colour: the 4K film tagged BT.2020 PQ, limited; the 1080p file untagged
/// (BT.709 assumed).
fn sample_colour(uhd: bool) -> crate::playback::status::VideoColour {
    use crate::playback::status::{
        ColourRange, ColourTags, Matrix, Primaries, Transfer, VideoColour,
    };
    if uhd {
        VideoColour {
            tagged: ColourTags {
                primaries: Primaries::Bt2020,
                transfer: Transfer::Pq,
                matrix: Matrix::Bt2020Ncl,
                range: ColourRange::Limited,
            },
            assumed: ColourTags {
                primaries: Primaries::Bt2020,
                transfer: Transfer::Bt2020_10,
                matrix: Matrix::Bt2020Ncl,
                range: ColourRange::Limited,
            },
        }
    } else {
        VideoColour {
            tagged: ColourTags {
                primaries: Primaries::Unspecified,
                transfer: Transfer::Unspecified,
                matrix: Matrix::Unspecified,
                range: ColourRange::Unspecified,
            },
            assumed: ColourTags {
                primaries: Primaries::Bt709,
                transfer: Transfer::Bt709,
                matrix: Matrix::Bt709,
                range: ColourRange::Limited,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn open(session: u64) -> PlaybackRequest {
        open_file(session, "a.mkv")
    }

    fn open_file(session: u64, name: &str) -> PlaybackRequest {
        PlaybackRequest::Open {
            session: SessionId(session),
            path: PathBuf::from("/storage/videos").join(name),
        }
    }

    fn position(f: &FakeSessions) -> Duration {
        f.progress().map_or(Duration::MAX, |p| p.position)
    }

    /// A file opened and started, with what the player said about it.
    fn opened(name: &str) -> (FakeSessions, Vec<PlaybackEvent>) {
        let mut f = FakeSessions::new();
        f.request(&open_file(1, name));
        let said = f.advance(OPEN_TIME);
        (f, said)
    }

    // moved from the text UI's fake player (step 9), which this replaced
    #[test]
    fn opens_plays_seeks_and_ends() {
        let s = SessionId(1);
        let mut f = FakeSessions::new();
        f.request(&open_file(1, "Film 2160p HDR.mkv"));
        assert_eq!(f.progress().map(|p| p.state), Some(PlayState::Opening));
        assert!(f.advance(OPEN_TIME / 2).is_empty());
        let said = f.advance(OPEN_TIME / 2);
        let kinds: Vec<&str> = said
            .iter()
            .map(|e| match e {
                PlaybackEvent::Media { .. } => "media",
                PlaybackEvent::Decoding { .. } => "decoding",
                PlaybackEvent::Output { .. } => "output",
                PlaybackEvent::Audio { .. } => "audio",
                PlaybackEvent::Subtitles { .. } => "subtitles",
                PlaybackEvent::SubtitleTracks { .. } => "subtitle tracks",
                PlaybackEvent::Started { .. } => "started",
                PlaybackEvent::Opening { .. }
                | PlaybackEvent::Paused { .. }
                | PlaybackEvent::Resumed { .. }
                | PlaybackEvent::Seeking { .. }
                | PlaybackEvent::Seeked { .. }
                | PlaybackEvent::Fallback { .. }
                | PlaybackEvent::Progress { .. }
                | PlaybackEvent::Ended { .. }
                | PlaybackEvent::Refused { .. } => "other",
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "media",
                "decoding",
                "output",
                "audio",
                "subtitles",
                "started"
            ]
        );
        assert!(said.iter().any(|e| matches!(e,
            PlaybackEvent::Output { output, .. } if output.dynamic == Dynamic::Hdr10)));
        f.advance(Duration::from_secs(10));
        let p = f.progress().expect("a session");
        assert_eq!(
            (p.state, p.position),
            (PlayState::Playing, Duration::from_secs(10))
        );
        assert_eq!(p.counters.shown, 239);
        assert_eq!(
            (p.at, p.advancing),
            (
                Monotonic::from_duration(OPEN_TIME + Duration::from_secs(10)),
                true
            ),
            "the fake's clock"
        );
        let back = PlaybackRequest::SeekBy {
            session: s,
            millis: -60_000,
        };
        f.request(&back);
        assert_eq!(position(&f), Duration::ZERO);
        f.request(&PlaybackRequest::SeekBy {
            session: s,
            millis: i64::MAX,
        });
        assert_eq!(
            f.advance(Duration::from_millis(1)),
            [PlaybackEvent::Ended {
                session: s,
                end: End::Finished
            }]
        );
        assert_eq!(f.progress(), None);
    }

    /// The fake's clock is set where a test's own clock is; the position taken at it moves
    /// on with it while the file plays, not while it opens or is paused.
    #[test]
    fn the_progress_is_stamped_with_the_settable_clock() {
        let s = SessionId(1);
        let mut f = FakeSessions::new();
        let start = Monotonic::from_duration(Duration::from_secs(5000));
        f.set_clock(start);
        f.request(&open(1));
        let p = f.progress().expect("a session");
        assert_eq!((p.at, p.advancing), (start, false), "opening");
        f.advance(OPEN_TIME);
        f.request(&PlaybackRequest::Play { session: s });
        f.advance(Duration::from_secs(3));
        let p = f.progress().expect("a session");
        assert_eq!(f.clock(), p.at);
        assert_eq!(
            p.at.saturating_since(start),
            OPEN_TIME + Duration::from_secs(3)
        );
        assert!(p.advancing);
        let later = Monotonic::from_nanos(p.at.nanos() + 500_000_000);
        assert_eq!(p.position_at(later, None), Duration::from_millis(3500));
        f.request(&PlaybackRequest::Pause { session: s });
        f.advance(Duration::from_secs(2));
        let paused = f.progress().expect("a session");
        assert!(!paused.advancing);
        assert_eq!(
            paused.position_at(Monotonic::from_nanos(paused.at.nanos() + 1), None),
            Duration::from_secs(3)
        );
    }

    #[test]
    fn chapters_or_the_setting_s_step_each_way() {
        let s = SessionId(1);
        let next = PlaybackRequest::Chapter {
            session: s,
            step: ChapterStep::Next,
        };
        let previous = PlaybackRequest::Chapter {
            session: s,
            step: ChapterStep::Previous,
        };
        let (mut f, _) = opened("Film 2160p.mkv");
        f.advance(Duration::from_secs(700));
        assert_eq!(f.request(&next).len(), 2, "Seeking, Seeked");
        assert_eq!(position(&f), Duration::from_secs(1200));
        f.advance(Duration::from_secs(2));
        f.request(&previous);
        assert_eq!(position(&f), Duration::from_secs(600));
        f.advance(Duration::from_secs(3100));
        let media = sample_media("Film 2160p.mkv");
        let chapter = f.progress().and_then(|p| p.chapter);
        assert_eq!(chapter, Some(6));
        assert_eq!(media.chapters[6].title, "The Long Night");
        // a file without chapters: 5 minutes
        let (mut f, _) = opened("clip.mkv");
        f.advance(Duration::from_secs(100));
        f.request(&next);
        assert_eq!(position(&f), Duration::from_secs(400));
        f.request(&previous);
        assert_eq!(position(&f), Duration::from_secs(100));
        assert_eq!(f.progress().and_then(|p| p.chapter), None);
    }

    #[test]
    fn a_failing_file_fails() {
        let (mut f, said) = opened("fail.mkv");
        assert_eq!(
            said,
            [PlaybackEvent::Ended {
                session: SessionId(1),
                end: End::Failed(Failure {
                    kind: FailureKind::VideoUnsupported,
                    errno: None
                })
            }]
        );
        assert!(f.advance(OPEN_TIME).is_empty());
        assert_eq!(f.current(), None);
    }

    #[test]
    fn a_file_whose_thread_is_left_behind_ends_failed_so() {
        let (mut f, _) = opened("Film.mkv");
        assert_eq!(
            f.left_behind(),
            [PlaybackEvent::Ended {
                session: SessionId(1),
                end: End::Failed(Failure {
                    kind: FailureKind::LeftBehind,
                    errno: None
                })
            }]
        );
        assert_eq!(f.current(), None);
        // and the core restarts: nothing more opens
        let open = open(2);
        assert_eq!(
            f.request(&open),
            [PlaybackEvent::Refused {
                request: open.clone(),
                refusal: Refusal::NoPlayer
            }]
        );
    }

    #[test]
    fn tracks_are_chosen_by_id_or_mode_and_refused_by_why() {
        let s = SessionId(1);
        let (mut f, said) = opened("clip.mkv");
        assert!(said.contains(&PlaybackEvent::Audio {
            session: s,
            audio: sample_audio("clip.mkv")
        }));
        let audio = |f: &mut FakeSessions, r: PlaybackRequest| match f.request(&r).as_slice() {
            [PlaybackEvent::Audio { audio, .. }] => Ok(*audio),
            [PlaybackEvent::Refused { refusal, .. }] => Err(*refusal),
            other => panic!("{other:?}"),
        };
        let select = |track| PlaybackRequest::SelectAudio {
            session: s,
            track: TrackId(track),
        };
        let a = audio(&mut f, select(2)).expect("the commentary decodes");
        assert_eq!(
            (a.track, a.chosen_by),
            (Some(TrackId(2)), ChosenBy::Request)
        );
        assert!(matches!(a.delivery, Some(Delivery::Decoded { .. })));
        assert_eq!(audio(&mut f, select(3)), Err(Refusal::NotPlayable));
        assert_eq!(
            audio(&mut f, select(4)),
            Err(Refusal::NoSuchTrack),
            "a subtitle's id"
        );
        // the cycle passes over what can't play
        let cycle = PlaybackRequest::CycleAudio { session: s };
        let a = audio(&mut f, cycle.clone()).expect("cycled");
        assert_eq!(a.track, Some(TrackId(1)));
        assert!(matches!(a.delivery, Some(Delivery::Passthrough { .. })));

        let subs = |f: &mut FakeSessions, r: PlaybackRequest| match f.request(&r).as_slice() {
            [PlaybackEvent::Subtitles { subtitles, .. }] => Ok(subtitles.selection),
            [PlaybackEvent::Refused { refusal, .. }] => Err(*refusal),
            other => panic!("{other:?}"),
        };
        let mode = |mode| PlaybackRequest::SetSubtitles { session: s, mode };
        assert_eq!(
            subs(&mut f, mode(SubtitleMode::ForcedOnly)),
            Ok(SubtitleSelection::Forced(Some(ForcedTrack {
                track: TrackId(5),
                pictures_only: false
            })))
        );
        assert_eq!(
            subs(&mut f, mode(SubtitleMode::On)),
            Ok(SubtitleSelection::Track(TrackId(4)))
        );
        assert_eq!(
            subs(&mut f, mode(SubtitleMode::Off)),
            Ok(SubtitleSelection::Off)
        );
        let pick = |track| PlaybackRequest::SelectSubtitles {
            session: s,
            track: TrackId(track),
        };
        assert_eq!(
            subs(&mut f, pick(5)),
            Ok(SubtitleSelection::Track(TrackId(5)))
        );
        assert_eq!(subs(&mut f, pick(6)), Err(Refusal::NotPlayable));
        assert_eq!(
            subs(&mut f, pick(1)),
            Err(Refusal::NoSuchTrack),
            "an audio id"
        );
        // off, forced only, each track that can be shown, off
        let cycle = PlaybackRequest::CycleSubtitles { session: s };
        subs(&mut f, mode(SubtitleMode::Off)).expect("off");
        let mut seen = Vec::new();
        for _ in 0..4 {
            seen.push(subs(&mut f, cycle.clone()).expect("cycled"));
        }
        assert_eq!(
            seen,
            [
                SubtitleSelection::Forced(Some(ForcedTrack {
                    track: TrackId(5),
                    pictures_only: false
                })),
                SubtitleSelection::Track(TrackId(4)),
                SubtitleSelection::Track(TrackId(5)),
                SubtitleSelection::Off,
            ]
        );
        // asked while the file opens: answered once it has; another session's: refused
        let mut f = FakeSessions::new();
        f.request(&open_file(1, "clip.mkv"));
        assert!(f.request(&select(2)).is_empty());
        let other = PlaybackRequest::SelectAudio {
            session: SessionId(9),
            track: TrackId(2),
        };
        assert_eq!(audio(&mut f, other), Err(Refusal::NotCurrent));
        let said = f.advance(OPEN_TIME);
        assert!(
            matches!(said.last(), Some(PlaybackEvent::Audio { audio, .. })
            if audio.track == Some(TrackId(2)))
        );
        // progress is answered at once, opening or not
        let mut f = FakeSessions::new();
        f.request(&open_file(1, "clip.mkv"));
        assert!(
            matches!(f.request(&PlaybackRequest::Progress { session: s }).as_slice(),
            [PlaybackEvent::Progress { progress, .. }] if progress.state == PlayState::Opening)
        );
    }

    #[test]
    fn a_session_opens_plays_and_ends_once() {
        let s = SessionId(1);
        let mut f = FakeSessions::new();
        assert_eq!(f.request(&open(1)), [PlaybackEvent::Opening { session: s }]);
        // asked while opening: carried out once the file plays, in order
        assert!(f.request(&PlaybackRequest::Play { session: s }).is_empty());
        let seek = PlaybackRequest::SeekBy {
            session: s,
            millis: 10_000,
        };
        assert!(f.request(&seek).is_empty());
        let started = f.started();
        assert!(
            matches!(started.first(), Some(PlaybackEvent::Media { .. })),
            "the file's facts first"
        );
        assert_eq!(
            started[5..],
            [
                PlaybackEvent::Started { session: s },
                PlaybackEvent::Resumed { session: s },
                PlaybackEvent::Seeking { session: s },
                PlaybackEvent::Seeked { session: s },
            ]
        );
        assert!(f.started().is_empty(), "started once");
        let chapter = PlaybackRequest::Chapter {
            session: s,
            step: ChapterStep::Next,
        };
        assert_eq!(f.request(&chapter).len(), 2);
        assert_eq!(
            f.finished(),
            [PlaybackEvent::Ended {
                session: s,
                end: End::Finished
            }]
        );
        // after its end, nothing names it; a request for it is refused
        assert!(f.finished().is_empty());
        assert_eq!(
            f.request(&PlaybackRequest::Pause { session: s }),
            [PlaybackEvent::Refused {
                request: PlaybackRequest::Pause { session: s },
                refusal: Refusal::NotCurrent
            }]
        );
    }

    /// The TV's standby stops the current file, playing, paused or opening (the core's
    /// default); with none current, nothing.
    #[test]
    fn the_tv_s_standby_stops_the_file() {
        let s = SessionId(1);
        let stopped = [PlaybackEvent::Ended {
            session: s,
            end: End::TvStandby,
        }];
        let mut f = FakeSessions::new();
        f.request(&open(1));
        f.started();
        assert!(f.playing());
        assert_eq!(f.tv_standby(), stopped, "playing");
        assert_eq!(f.current(), None);
        assert!(f.tv_standby().is_empty(), "nothing current");
        let mut f = FakeSessions::new();
        f.request(&open(1));
        f.started();
        f.request(&PlaybackRequest::Pause { session: s });
        assert!(!f.playing());
        assert_eq!(f.tv_standby(), stopped, "paused");
        let mut f = FakeSessions::new();
        f.request(&open(1));
        assert_eq!(f.tv_standby(), stopped, "opening");
        assert!(f.started().is_empty(), "its file's news goes nowhere");
    }

    #[test]
    fn an_open_replaces_and_a_stop_ends_at_once() {
        let (a, b) = (SessionId(1), SessionId(2));
        let mut f = FakeSessions::new();
        f.request(&open(1));
        assert_eq!(
            f.request(&open(1)),
            [PlaybackEvent::Refused {
                request: open(1),
                refusal: Refusal::InUse
            }]
        );
        assert_eq!(
            f.request(&open(2)),
            [
                PlaybackEvent::Ended {
                    session: a,
                    end: End::Replaced
                },
                PlaybackEvent::Opening { session: b },
            ]
        );
        // a stop while opening ends it at once; what waited is dropped with it
        f.request(&PlaybackRequest::Play { session: b });
        assert_eq!(
            f.request(&PlaybackRequest::Stop { session: b }),
            [PlaybackEvent::Ended {
                session: b,
                end: End::Stopped
            }]
        );
        assert!(f.started().is_empty());
        assert!(f.fallback(Fallback::Silent, Some(5)).is_empty());
        assert!(f.mode_gone().is_empty());
    }
}
