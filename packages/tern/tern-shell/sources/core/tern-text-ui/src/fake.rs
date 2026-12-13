// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A player that plays nothing: it implements `PlayerControl` with made-up but plausible
//! status (an HDR10 4K film with TrueHD passthrough when the name says "2160p" or "HDR", a
//! 1080p SDR one otherwise; "fail" in the name fails), and moves its clock when told. For
//! the tests, the screens' snapshots and the demo; the real player is `tern-media`'s.
//!
//! It takes the API's playback requests as the core's player does ([`FakePlayer::request`]):
//! those for the session it opened last only, as the core passes on only those. Beside it,
//! `tern_api::fake::FakeCore` takes every request and answers as the core does, sessions
//! included; [`player_moved`] tells it what this player did (opened the file, ended, failed),
//! as the core's player tells the core. The player's state isn't in the API until ADR-0011's
//! step 9, and this fake's model moves into the fake core with it.

use std::path::Path;
use std::time::Duration;

use tern_api::fake::FakeCore;
use tern_api::playback::{self, Failure, FailureKind, PlaybackRequest, SessionId};
use tern_api::{CoreEvent, Request};
use tern_core::chapters::{self, Chapter, ChapterJump, ChapterStep};
use tern_core::settings::Settings;
use tern_core::status::{
    AudioInfo, DisplayInfo, Dynamic, PlayerControl, PlayerState, PlayerStatus, VideoInfo,
};

/// How long the fake takes to open a file.
pub const OPEN_TIME: Duration = Duration::from_millis(400);
pub const DEFAULT_DURATION: Duration = Duration::from_secs(2 * 3600 + 11 * 60 + 7);

#[derive(Clone, Debug, Default)]
pub struct FakePlayer {
    status: PlayerStatus,
    /// Time spent opening, and whether play was asked for meanwhile.
    opening_for: Duration,
    play_when_open: bool,
    fail: Option<String>,
    /// Every call, for tests: "open name", "play", "seek +10", ...
    pub calls: Vec<String>,
    /// The settings last given.
    configured: Option<Box<Settings>>,
    /// The session of the file opened last: requests for others aren't this player's.
    session: Option<SessionId>,
}

impl FakePlayer {
    pub fn new() -> FakePlayer {
        FakePlayer::default()
    }

    /// Moves the fake's clock on by `dt`: opening finishes, the position and counters run,
    /// the end ends.
    pub fn advance(&mut self, dt: Duration) {
        match self.status.state {
            PlayerState::Opening => {
                self.opening_for += dt;
                if self.opening_for >= OPEN_TIME {
                    if let Some(reason) = self.fail.take() {
                        self.status = PlayerStatus {
                            state: PlayerState::Failed(reason),
                            name: std::mem::take(&mut self.status.name),
                            opened: self.status.opened,
                            ..PlayerStatus::default()
                        };
                        return;
                    }
                    self.fill_info();
                    self.status.state = if self.play_when_open {
                        PlayerState::Playing
                    } else {
                        PlayerState::Paused
                    };
                }
            }
            PlayerState::Playing => {
                let duration = self.status.duration;
                let position = (self.status.position + dt).min(duration);
                let rate = self
                    .status
                    .video
                    .as_ref()
                    .map_or((24000, 1001), |v| v.frame_rate);
                let frames =
                    |d: Duration| (d.as_secs_f64() * rate.0 as f64 / rate.1.max(1) as f64) as u64;
                self.status.counters.shown +=
                    frames(position).saturating_sub(frames(self.status.position));
                self.status.position = position;
                if position >= duration {
                    self.status.state = PlayerState::Ended;
                }
            }
            _ => {}
        }
    }

    fn fill_info(&mut self) {
        let name = self.status.name.to_ascii_lowercase();
        let uhd = name.contains("2160") || name.contains("hdr") || name.contains("4k");
        self.status.duration = DEFAULT_DURATION;
        if uhd {
            self.status.video = Some(VideoInfo {
                codec: "hevc".into(),
                width: 3840,
                height: 2160,
                frame_rate: (24000, 1001),
                bit_depth: 10,
                dynamic: Dynamic::Hdr10,
                hardware: true,
                decoder: String::new(),
                ..VideoInfo::default()
            });
            self.status.display = Some(DisplayInfo {
                width: 3840,
                height: 2160,
                refresh_millihertz: 23976,
                dynamic: Dynamic::Hdr10,
                max_bpc: 12,
                colorspace: "BT2020_RGB".into(),
                output_format: "RGB".into(),
                mode_match: "exact".into(),
            });
            self.status.audio = Some(AudioInfo {
                codec: "truehd".into(),
                language: "eng".into(),
                passthrough: true,
                atmos: true,
                stream_rate: 48000,
                stream_channels: 8,
                wire_rate: 192000,
                wire_channels: 8,
                hbr: true,
                note: String::new(),
                downmix: String::new(),
                ..AudioInfo::default()
            });
            // a disc's chapters: every 10 minutes, the seventh with a title
            self.status.chapters = (0..13)
                .map(|i| Chapter {
                    start: Duration::from_secs(i * 600),
                    title: if i == 6 {
                        "The Long Night".into()
                    } else {
                        format!("Chapter {:02}", i + 1)
                    },
                })
                .collect();
        } else {
            self.status.video = Some(VideoInfo {
                codec: "h264".into(),
                width: 1920,
                height: 1080,
                frame_rate: (24000, 1001),
                bit_depth: 8,
                dynamic: Dynamic::Sdr,
                hardware: false,
                decoder: String::new(),
                ..VideoInfo::default()
            });
            self.status.display = Some(DisplayInfo {
                width: 1920,
                height: 1080,
                refresh_millihertz: 23976,
                dynamic: Dynamic::Sdr,
                max_bpc: 8,
                colorspace: "Default".into(),
                output_format: "RGB".into(),
                mode_match: "exact".into(),
            });
            self.status.audio = Some(AudioInfo {
                codec: "ac3".into(),
                language: "eng".into(),
                passthrough: true,
                atmos: false,
                stream_rate: 48000,
                stream_channels: 6,
                wire_rate: 48000,
                wire_channels: 2,
                hbr: false,
                note: String::new(),
                downmix: String::new(),
                ..AudioInfo::default()
            });
        }
        self.status.av_offset_micros = 1200;
    }

    /// Sets the status outright (for tests and snapshots).
    pub fn set_status(&mut self, status: PlayerStatus) {
        self.status = status;
    }

    /// The settings last given with `configure`.
    pub fn configured(&self) -> Option<&Settings> {
        self.configured.as_deref()
    }

    /// Carries out a playback request, as the core does with its player: an `Open`, and
    /// what names the session opened last; a browsing or settings request isn't the player's.
    pub fn request(&mut self, request: &Request) {
        let r = match request {
            Request::Playback(r) => r,
            Request::Browse(_) | Request::Settings(_) => return,
        };
        if let PlaybackRequest::Open { session, path } = r {
            self.session = Some(*session);
            return self.open(path);
        }
        if self.session != Some(r.session()) {
            return;
        }
        match r {
            PlaybackRequest::Play { .. } => self.play(),
            PlaybackRequest::Pause { .. } => self.pause(),
            PlaybackRequest::SeekBy { millis, .. } => self.seek(*millis as f64 / 1000.0, true),
            PlaybackRequest::Chapter {
                step: playback::ChapterStep::Next,
                ..
            } => self.chapter(ChapterStep::Next),
            PlaybackRequest::Chapter {
                step: playback::ChapterStep::Previous,
                ..
            } => self.chapter(ChapterStep::Previous),
            PlaybackRequest::Stop { .. } => {
                self.session = None;
                self.stop();
            }
            PlaybackRequest::CycleSubtitles { .. } => self.cycle_subtitles(),
            PlaybackRequest::CycleAudio { .. } => self.cycle_audio(),
            // placeholder: this fake has no tracks to choose and no progress to tell (the fake
            // core answers them)
            PlaybackRequest::SelectAudio { .. }
            | PlaybackRequest::SelectSubtitles { .. }
            | PlaybackRequest::SetSubtitles { .. }
            | PlaybackRequest::Progress { .. }
            | PlaybackRequest::Open { .. } => {}
        }
    }

    /// The core's policies acting on this player, as the core's player takes them: the TV's
    /// standby pauses (`paused`), a mode the TV no longer takes stops (`stopped`). Gives what
    /// the fake core said back, after doing it.
    pub fn follow(&mut self, said: Vec<CoreEvent>) -> Vec<CoreEvent> {
        use tern_api::playback::PlaybackEvent as E;
        for e in &said {
            match e {
                CoreEvent::Playback(E::Paused { .. }) => self.pause(),
                CoreEvent::Playback(E::Ended { .. }) => {
                    self.session = None;
                    self.stop();
                }
                CoreEvent::Playback(
                    E::Opening { .. }
                    | E::Started { .. }
                    | E::Resumed { .. }
                    | E::Seeking { .. }
                    | E::Seeked { .. }
                    | E::Fallback { .. }
                    | E::Media { .. }
                    | E::Decoding { .. }
                    | E::Output { .. }
                    | E::Audio { .. }
                    | E::Subtitles { .. }
                    | E::Progress { .. }
                    | E::Refused { .. },
                )
                | CoreEvent::Input(_)
                | CoreEvent::Tv(_)
                | CoreEvent::Browse(_)
                | CoreEvent::Settings(_) => {}
            }
        }
        said
    }
}

/// What the core says when this fake player went from `before` to `now`, as the core's player
/// tells the core: the file opened (it plays, or waits paused), played to its end, or failed
/// opening (its fake reason is a decoder it lacks: a video format it can't play).
pub fn player_moved(
    core: &mut FakeCore,
    before: &PlayerState,
    now: &PlayerState,
) -> Vec<CoreEvent> {
    match (before, now) {
        (PlayerState::Opening, PlayerState::Playing | PlayerState::Paused) => core.started(),
        (PlayerState::Opening, PlayerState::Failed(_)) => core.failed(Failure {
            kind: FailureKind::VideoUnsupported,
            errno: None,
        }),
        (PlayerState::Playing | PlayerState::Paused, PlayerState::Ended) => core.finished(),
        _ => Vec::new(),
    }
}

impl PlayerControl for FakePlayer {
    fn configure(&mut self, settings: &Settings) {
        self.calls.push("configure".into());
        self.configured = Some(Box::new(settings.clone()));
    }

    fn open(&mut self, path: &Path) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.calls.push(format!("open {name}"));
        self.fail = name
            .to_ascii_lowercase()
            .contains("fail")
            .then(|| "no decoder for this stream".to_string());
        self.status = PlayerStatus {
            state: PlayerState::Opening,
            name,
            opened: self.status.opened + 1,
            ..PlayerStatus::default()
        };
        self.opening_for = Duration::ZERO;
        self.play_when_open = false;
    }

    fn play(&mut self) {
        self.calls.push("play".into());
        match self.status.state {
            PlayerState::Opening => self.play_when_open = true,
            PlayerState::Paused => self.status.state = PlayerState::Playing,
            _ => {}
        }
    }

    fn pause(&mut self) {
        self.calls.push("pause".into());
        match self.status.state {
            PlayerState::Opening => self.play_when_open = false,
            PlayerState::Playing => self.status.state = PlayerState::Paused,
            _ => {}
        }
    }

    fn seek(&mut self, seconds: f64, relative: bool) {
        self.calls.push(if relative {
            format!("seek {seconds:+}")
        } else {
            format!("seek to {seconds}")
        });
        if !matches!(
            self.status.state,
            PlayerState::Playing | PlayerState::Paused
        ) {
            return;
        }
        let duration = self.status.duration.as_secs_f64();
        let base = if relative {
            self.status.position.as_secs_f64()
        } else {
            0.0
        };
        let target = (base + seconds).clamp(0.0, duration);
        self.status.position = Duration::from_secs_f64(target);
    }

    fn chapter(&mut self, step: ChapterStep) {
        self.calls.push(match step {
            ChapterStep::Next => "chapter next".into(),
            ChapterStep::Previous => "chapter previous".into(),
        });
        // as far as `seek` goes: the end
        let last = (!self.status.duration.is_zero()).then_some(self.status.duration);
        let jump = chapters::step(&self.status.chapters, self.status.position, step, last);
        match jump {
            ChapterJump::To { position, .. } => self.seek(position.as_secs_f64(), false),
            ChapterJump::Stay => {}
            ChapterJump::NoChapters => match step {
                ChapterStep::Next => self.seek(chapters::FALLBACK_SECONDS, true),
                ChapterStep::Previous => self.seek(-chapters::FALLBACK_SECONDS, true),
            },
        }
    }

    fn stop(&mut self) {
        self.calls.push("stop".into());
        self.status = PlayerStatus {
            opened: self.status.opened,
            ..PlayerStatus::default()
        };
    }

    fn status(&self) -> PlayerStatus {
        self.status.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_plays_seeks_and_ends() {
        let mut p = FakePlayer::new();
        p.open(Path::new("/storage/videos/Film 2160p HDR.mkv"));
        p.play();
        assert_eq!(p.status().state, PlayerState::Opening);
        p.advance(OPEN_TIME);
        let s = p.status();
        assert_eq!(s.state, PlayerState::Playing);
        assert_eq!(s.display.as_ref().map(|d| d.dynamic), Some(Dynamic::Hdr10));
        p.advance(Duration::from_secs(10));
        assert_eq!(p.status().position, Duration::from_secs(10));
        assert_eq!(p.status().counters.shown, 239);
        p.seek(-60.0, true);
        assert_eq!(p.status().position, Duration::ZERO);
        p.seek(1e9, true);
        p.advance(Duration::from_millis(1));
        assert_eq!(p.status().state, PlayerState::Ended);
        p.stop();
        assert_eq!(p.status().state, PlayerState::Idle);
        assert_eq!(p.status().opened, 1, "the count of opens stays");
    }

    #[test]
    fn chapters_or_a_minute_each_way() {
        let mut p = FakePlayer::new();
        p.open(Path::new("Film 2160p.mkv"));
        p.play();
        p.advance(OPEN_TIME);
        p.advance(Duration::from_secs(700));
        p.chapter(ChapterStep::Next);
        assert_eq!(p.status().position, Duration::from_secs(1200));
        p.advance(Duration::from_secs(2));
        p.chapter(ChapterStep::Previous);
        assert_eq!(p.status().position, Duration::from_secs(600));
        assert_eq!(
            chapters::label(&p.status().chapters, Duration::from_secs(3700)).as_deref(),
            Some("Chapter 7/13 · The Long Night")
        );
        // a file without chapters: 60 s
        let mut p = FakePlayer::new();
        p.open(Path::new("clip.mkv"));
        p.play();
        p.advance(OPEN_TIME);
        p.advance(Duration::from_secs(100));
        p.chapter(ChapterStep::Next);
        assert_eq!(p.status().position, Duration::from_secs(160));
        p.chapter(ChapterStep::Previous);
        assert_eq!(p.status().position, Duration::from_secs(100));
    }

    #[test]
    fn a_failing_file_fails() {
        let mut p = FakePlayer::new();
        p.open(Path::new("fail.mkv"));
        p.advance(OPEN_TIME);
        assert!(matches!(p.status().state, PlayerState::Failed(_)));
        assert_eq!(p.status().name, "fail.mkv");
        p.open(Path::new("fail.mkv"));
        assert_eq!(p.status().opened, 2);
    }
}
