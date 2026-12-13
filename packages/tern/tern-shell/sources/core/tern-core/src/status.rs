// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What the player reports: the contract between `tern-media`, which fills it in, and the UI,
//! which shows it (docs/tern-shell/architecture.md). Plain data; `media-dev` owns this module
//! and adds fields as playback needs them, without renaming what the UI already reads.

use std::sync::Arc;
use std::time::Duration;

use crate::chapters::{Chapter, ChapterStep};
use crate::settings::Settings;

/// Where playback stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PlayerState {
    #[default]
    Idle,
    Opening,
    Playing,
    Paused,
    Ended,
    Failed(String),
}

/// The transfer characteristic of the video, and of the output once it is set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dynamic {
    #[default]
    Sdr,
    Hdr10,
    Hlg,
}

/// The video stream as the file declares it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VideoInfo {
    pub codec: String,
    pub width: u32,
    pub height: u32,
    /// Frames per second as a fraction, for example 24000/1001.
    pub frame_rate: (u32, u32),
    pub bit_depth: u8,
    pub dynamic: Dynamic,
    /// True when the decoder runs in hardware and its buffers go to the plane uncopied.
    pub hardware: bool,
    /// The decoder for the overlay once the first frame says ("hardware", or "software
    /// h264, 4 threads", with ", bwdif" while it deinterlaces); empty before.
    pub decoder: String,
}

/// The display as the player set it for this file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DisplayInfo {
    pub width: u32,
    pub height: u32,
    /// The mode's exact refresh rate in millihertz (23976 for 23.976 Hz).
    pub refresh_millihertz: u32,
    pub dynamic: Dynamic,
    /// The connector's `max bpc` as set; 0 when unknown.
    pub max_bpc: u8,
    /// The connector's colourspace property by name, empty when unknown.
    pub colorspace: String,
    /// The signal format on the wire where the driver tells ("YCbCr 4:2:2", "RGB"), else empty.
    pub output_format: String,
    /// How the mode relates to the frame rate ("exact", "2x", "no match"), empty when idle.
    pub mode_match: String,
}

/// The audio stream and what goes out over HDMI.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioInfo {
    pub codec: String,
    /// The stream's language tag as the file has it ("eng", "ger"), empty when it has none.
    pub language: String,
    /// True when the stream is sent as it is (IEC 61937), false when decoded (`wire_rate` set:
    /// LPCM) or silent (`wire_rate` 0).
    pub passthrough: bool,
    /// True when the stream says it carries Atmos (TrueHD or E-AC3 with object audio).
    pub atmos: bool,
    /// The stream's own sample rate and channel count.
    pub stream_rate: u32,
    pub stream_channels: u8,
    /// The rate and channel count of the ALSA stream that carries it (192000 and 8 for TrueHD).
    pub wire_rate: u32,
    pub wire_channels: u8,
    /// High bitrate audio (8 channels at 192 kHz carrying a 768 kHz link): TrueHD, DTS-HD MA.
    pub hbr: bool,
    /// Why the audio is not passed through, when it isn't ("the sink doesn't list E-AC3").
    pub note: String,
    /// Decoded to fewer channels than the stream has: "5.1 to 2.0"; else empty.
    pub downmix: String,
}

/// Counters since the file was opened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    /// Frames shown, each on its own refresh.
    pub shown: u64,
    /// Frames skipped to catch up with the audio.
    pub dropped: u64,
    /// Of `dropped`, the frames a software decoder was too slow for: decoded behind the
    /// clock and not shown, or not decoded while it caught up.
    pub dropped_decoding: u64,
    /// Refreshes on which the previous frame was shown again.
    pub repeated: u64,
    /// Commits that missed the refresh they were meant for.
    pub late: u64,
    pub audio_underruns: u64,
    /// Of `dropped`, the frames dropped in one jump after a stall or a big jump in the clock.
    pub dropped_in_jumps: u64,
    /// Frames the decoder flagged as corrupt (shown anyway).
    pub corrupt: u64,
    /// Packets or frames the decoder refused with an error (skipped; playback goes on).
    pub decode_errors: u64,
}

/// A snapshot the UI can read at any time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerStatus {
    pub state: PlayerState,
    /// The file being played, for the title line; empty when idle.
    pub name: String,
    /// How many files the player has been asked to open, this one included (0 before the
    /// first). It changes with every open, so the UI can tell this file's status from the
    /// previous one's even when both failed with the same words.
    pub opened: u64,
    pub position: Duration,
    /// Zero when the file doesn't say.
    pub duration: Duration,
    pub video: Option<VideoInfo>,
    pub display: Option<DisplayInfo>,
    pub audio: Option<AudioInfo>,
    /// What subtitles show, for the overlay: "Forced only: #3 eng PGS", "Off", "#4 eng SRT";
    /// empty when the file has no subtitle stream.
    pub subtitles: String,
    /// How many audio streams the file has (the audio key steps through them).
    pub audio_tracks: usize,
    pub counters: Counters,
    /// Audio position minus video position at the last shown frame, in microseconds.
    pub av_offset_micros: i64,
    /// The file's chapters in order, on the same timeline as `position`; empty when it has
    /// none (`tern_core::chapters::label` says which one plays). Shared with the player, so
    /// a status read doesn't copy the list.
    pub chapters: Arc<[Chapter]>,
}

/// What the player tells the caller as it happens, beside the status it can read at any time.
/// Every event after an `Opening` and before the next is about the file that `Opening` began,
/// so a caller that counts its opens knows which file each event is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlayerEvent {
    /// The player began on a file: one for each `open`, in the order given, before any other
    /// event about that file (the file before it is finished by then).
    Opening,
    /// The file plays (after opening, the mode switch and the TV's settle time).
    Started,
    /// The file played to its end; the display is back in the UI mode.
    Ended,
    /// Opening or playing failed; the display is back in the UI mode.
    Failed(Failure),
    /// The display mode or HDR state changed (the status says to what).
    ModeChanged,
    /// A `pause` was carried out (one for each, also when the file was paused already).
    Paused,
    /// A `play` was carried out (one for each, also when the file played already).
    Resumed,
    /// A `seek` or `chapter` began: the picture waits for the new position.
    Seeking,
    /// Its picture is there (a chapter step that stays where it is gives both at once). A
    /// seek that fails gives `Failed` instead.
    Seeked,
    /// The file was stopped by `stop`: its threads joined, the display back in the UI mode.
    Stopped,
    /// Something failed and the file goes on without it, by the fallback.
    Fallback(Failure, Fallback),
}

/// Why a file can't be played, or stopped playing, or plays on without something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub kind: FailureKind,
    /// The system's error number behind it, when there is one.
    pub errno: Option<i32>,
    /// The player's words for the journal and the status (`PlayerState::Failed`).
    pub text: String,
}

impl Failure {
    pub fn new(kind: FailureKind, errno: Option<i32>, text: impl Into<String>) -> Failure {
        Failure {
            kind,
            errno,
            text: text.into(),
        }
    }
}

/// What failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    /// The file isn't there.
    NotFound,
    /// The file is there but can't be read (permission, a read error, a share gone).
    Unreadable,
    /// The file is not media the player reads.
    NotMedia,
    /// The file has no video stream.
    NoVideo,
    /// The file's video is in a format (a codec) the player has no decoder for.
    VideoUnsupported,
    /// The display refused the file's mode (and, for a failure, every fallback).
    ModeRefused,
    /// The audio output failed.
    AudioSink,
    /// The video decoder failed.
    Decoder,
    /// The display failed while the file played.
    Display,
    /// No picture came in time (at the start, or after a seek).
    Stalled,
    /// No display yet: the program's stand-in for the player.
    NoDisplay,
    /// The player couldn't be made: the program's stand-in for it.
    NoPlayer,
    /// A thread couldn't start.
    Internal,
}

/// How a file goes on after a failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fallback {
    /// Without sound.
    Silent,
    /// In the file's mode, in SDR.
    Sdr,
    /// In the UI's mode, in SDR.
    UiMode,
}

/// Why a command didn't reach the player ([`PlayerControl::dropped`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dropped {
    /// Its queue is full (it is opening or seeking and has many commands waiting).
    Busy,
    /// It has stopped.
    Stopped,
}

/// The commands the UI gives the player. `tern-media`'s player implements it; tests use a fake.
/// No call blocks: the result shows up in `status`.
pub trait PlayerControl {
    fn open(&mut self, path: &std::path::Path);
    fn play(&mut self);
    fn pause(&mut self);
    /// Seek by `seconds` from the current position when `relative`, else to that position.
    fn seek(&mut self, seconds: f64, relative: bool);
    /// To the next chapter's start, or the current or previous one's
    /// (`tern_core::chapters::step`); a file without chapters seeks by 60 s instead.
    fn chapter(&mut self, step: ChapterStep);
    fn stop(&mut self);
    fn status(&self) -> PlayerStatus;
    /// The settings for the files opened from now on (a file playing keeps its own). Given
    /// before an `open`, they apply to that file.
    fn configure(&mut self, _settings: &Settings) {}
    /// The subtitle key: off, forced only, then each subtitle stream in turn
    /// (`tern_core::subtitle::cycle`).
    fn cycle_subtitles(&mut self) {}
    /// The audio key: the next audio stream that can play.
    fn cycle_audio(&mut self) {}
    /// Whether the command just given (any of the above) was dropped, not taken, and why;
    /// once (the next command's answer replaces it).
    fn dropped(&mut self) -> Option<Dropped> {
        None
    }
}
