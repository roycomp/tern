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
    /// How it is decoded, typed: when the decoder is made, and at each change (what `decoder`
    /// words).
    pub decoding: Option<Decoding>,
    /// A Dolby Vision stream (played as its base layer): its profile and base-layer
    /// compatibility id.
    pub dolby_vision: Option<(u8, u8)>,
    /// The colour tags as the file gives them.
    pub colour: crate::colour::ColourTags,
    /// What Tern assumes for a tag the file doesn't give (`ColourTags::assumed`).
    pub assumed_colour: crate::colour::ColourTags,
}

/// How the video is decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decoding {
    /// The Pi's HEVC block.
    Hardware,
    /// FFmpeg on the CPU.
    Software(SoftwareDecoding),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SoftwareDecoding {
    /// FFmpeg's decoder's name.
    pub decoder: String,
    pub threads: u32,
    pub threading: Threading,
    /// How frames reach the plane; none until the first frame says.
    pub conversion: Option<Conversion>,
    /// Interlaced frames are deinterlaced (bwdif, a frame per field).
    pub deinterlacing: bool,
}

/// How a software decoder uses its threads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Threading {
    Frame,
    Slice,
    /// One thread, or FFmpeg doesn't say.
    Unknown,
}

/// How a software-decoded frame reaches the plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conversion {
    Copied,
    Converted,
}

/// The display as set for the file, typed.
#[derive(Clone, Debug, PartialEq)]
pub struct OutputInfo {
    /// The mode on screen.
    pub mode: OutputMode,
    /// The mode asked for (the TV may have refused it, and a fallback been taken).
    pub asked: OutputMode,
    /// How the mode was chosen for the video.
    pub matched: crate::mode::ModeMatch,
    /// The refresh rate is adjusted to the video (the settings' "Adjust refresh rate").
    pub adjusting: bool,
    pub dynamic: Dynamic,
    pub asked_dynamic: Dynamic,
    pub max_bpc: Option<u8>,
    /// The connector's `Colorspace` value as the kernel names it.
    pub colorimetry: Option<String>,
    /// The static HDR metadata sent.
    pub metadata: Option<crate::hdr::HdrMetadata>,
    /// HDR video sent as SDR: why.
    pub sdr: Option<SdrReason>,
}

/// A display mode, as the status gives it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutputMode {
    pub width: u32,
    pub height: u32,
    /// The exact refresh rate in Hz, `(num, den)`.
    pub refresh: Option<(u64, u64)>,
    pub interlaced: bool,
}

impl OutputMode {
    pub fn of(m: &crate::mode::ModeTiming) -> OutputMode {
        OutputMode {
            width: u32::from(m.hdisplay),
            height: u32::from(m.vdisplay),
            refresh: m.refresh(),
            interlaced: m.flags & crate::mode::FLAG_INTERLACE != 0,
        }
    }
}

/// Why HDR video goes out as SDR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SdrReason {
    Off,
    NoHdrProperty,
    NoHdrBlock,
    NoPq,
    NoHlg,
    /// The TV refused the HDR mode: the fallback to SDR.
    Refused,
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
    /// The track that plays (its stream index); none when none does.
    pub track: Option<usize>,
    /// How it goes out, typed (as it was meant, when the output failed).
    pub delivery: Option<AudioDelivery>,
    /// The output failed: silent, with the system's error number when there is one.
    pub failed: Option<Option<i32>>,
    /// Chosen by a command (a cycle, a selection), not when the file opened.
    pub by_request: bool,
}

/// How the audio goes out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioDelivery {
    /// As IEC 61937, in this wire format.
    Passthrough(crate::iec61937::WireFormat),
    /// Decoded to PCM, folded together when the sink has fewer speakers.
    Decoded {
        rate: u32,
        channels: u8,
        downmix: Option<crate::pcm::Downmix>,
    },
}

/// An audio track of the file, and whether and how it can play here.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioTrackInfo {
    pub stream: crate::audio::AudioStream,
    pub playable: crate::audio::Playable,
}

/// What subtitles show, typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubtitleInfo {
    pub selection: crate::subtitle::Selection,
    /// The selected track can't be shown, and since when.
    pub failed: Option<SubtitleFailure>,
    /// Chosen by a command, not when the file opened.
    pub by_request: bool,
}

/// When the subtitles chosen turned out not to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubtitleFailure {
    /// As the file opened.
    Opening,
    /// On a change since.
    Change,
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
    /// The playback clock's position when the presenter last took it (a few times a second).
    pub position: Duration,
    /// When `position` was taken, on `CLOCK_MONOTONIC` (the display's clock, the main
    /// loop's); none before the presenter first took it.
    pub position_at: Option<Duration>,
    /// The playback clock ran when `position` was taken: not stopped (opening, settling,
    /// seeking) nor frozen (paused, refilling after an underrun).
    pub advancing: bool,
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
    /// How far a `chapter` goes in this file when it has fewer than two chapters
    /// (`Settings::step_without_chapters` as the file opened).
    pub step_without_chapters: Duration,
    /// The display as set for the file, typed; none until set.
    pub output: Option<OutputInfo>,
    /// The file's audio tracks, in file order, and whether and how each can play here (as
    /// the file opened). Shared, as `chapters`.
    pub audio_list: Arc<[AudioTrackInfo]>,
    /// The file's subtitle tracks, then the files beside it. Shared, as `chapters`.
    pub subtitle_list: Arc<[crate::subtitle::SubtitleStream]>,
    /// What subtitles show, from the file's open on (`Off` for a file without subtitle
    /// tracks); none before.
    pub subtitle: Option<SubtitleInfo>,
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
    /// The file played to its end; the display is back in the UI mode, or, for a file followed
    /// by another ([`PlayerControl::set_followed`]), about to be unless that one opens at once.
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
    /// The end of a file (a stop, an open of another, its end or its failure) gave up on its
    /// video decode thread, which didn't stop in 3 s (stuck inside FFmpeg or the driver): the
    /// display is back in the UI mode and the player takes the next file, but the thread
    /// holds what it had (the decoder's device and its CMA memory) until the program
    /// restarts. Comes before the event that ends that file (`Stopped`, `Ended`, `Failed`, or
    /// the next file's `Opening`); a file that ends by its end or a failure then ends
    /// `Failed` with [`FailureKind::LeftBehind`]. Only for the decode thread: another thread
    /// late at the end (the demuxer in a slow read of a share) is left too, logged, but
    /// holds only the read-only file and ends by itself once its call returns.
    LeftBehind,
    /// Something failed and the file goes on without it, by the fallback.
    Fallback(Failure, Fallback),
    /// A part of the status the core tells on change changed without another event saying so
    /// (the decoder, a subtitle track that can't be shown): look again.
    Changed,
    /// The answer to a track command (`cycle_audio`, `select_audio`, `cycle_subtitles`,
    /// `select_subtitles`, `set_subtitle_mode`), in order: what it changed (the status has the
    /// new state, also when nothing changed), or why it was refused.
    TrackDone(Result<TrackKind, TrackRefusal>),
    /// The answer to `add_subtitle`, one for each, in order: the index of its track (listed in
    /// the status, and what shows there already), or why it isn't there:
    /// [`TrackRefusal::NoSuchTrack`] for a file that isn't one kept for the film playing (or
    /// none plays), [`TrackRefusal::NotPlayable`] for one that can't be read or shown.
    SubtitleAdded(Result<usize, TrackRefusal>),
}

/// Which tracks a track command was about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Audio,
    Subtitles,
}

/// Why a track command was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackRefusal {
    /// No track of the file of that kind has that index.
    NoSuchTrack,
    /// The track can't play here.
    NotPlayable,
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
    /// The file's video decode thread didn't stop when it ended and was left behind, holding
    /// the decoder (its device and CMA memory) until the program restarts
    /// ([`PlayerEvent::LeftBehind`]); what else failed is in the text.
    LeftBehind,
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
    /// (`tern_core::chapters::step`); a file without chapters seeks by
    /// `Settings::step_without_chapters` instead.
    fn chapter(&mut self, step: ChapterStep);
    fn stop(&mut self);
    /// The TV went to standby: the HDMI audio kept running through a pause
    /// (`Settings::audio_keep_alive`) closes now, as the limit would close it, so the sound
    /// system may sleep too; until the next `play`, no pause keeps it running. The core gives
    /// it to a paused file only (after the standby's own pause). No default: a wrapper that
    /// let it fall would keep the sound system fed for the whole limit.
    fn release_audio(&mut self);
    /// Whether another file is to follow the one playing or being opened (off at each
    /// `open`): one that plays to its end then leaves the screen in its output for a moment,
    /// for the open that comes at once, so two files alike play without a mode change between
    /// them. No default: a wrapper that let it fall would bring the mode changes back
    /// unnoticed.
    fn set_followed(&mut self, followed: bool);
    fn status(&self) -> PlayerStatus;
    /// The settings for the files opened from now on (a file playing keeps its own). Given
    /// before an `open`, they apply to that file.
    fn configure(&mut self, _settings: &Settings) {}
    // The track commands: a player that takes one answers it with one
    // `PlayerEvent::TrackDone`, in order, so none has a default (a wrapper that let one fall
    // would leave its answer missing).
    /// The subtitle key: off, forced only, then each subtitle stream in turn
    /// (`tern_core::subtitle::cycle`).
    fn cycle_subtitles(&mut self);
    /// The audio key: the next audio stream that can play.
    fn cycle_audio(&mut self);
    /// Plays the audio stream of this index, for this file.
    fn select_audio(&mut self, index: usize);
    /// Shows the subtitle stream of this index, all of it, for this file.
    fn select_subtitles(&mut self, index: usize);
    /// Subtitles by a mode, chosen as when the file opened, for this file.
    fn set_subtitle_mode(&mut self, mode: crate::subtitle::SubtitleMode);
    /// Lists a subtitle got online for the file playing, by its path in the film's folder
    /// (`crate::kept`), after the other tracks, and shows it from the picture on screen on,
    /// playing or paused, with no seek. One listed already is read again (its times
    /// corrected) and shown. Answered by one [`PlayerEvent::SubtitleAdded`].
    fn add_subtitle(&mut self, path: &std::path::Path);
    /// Whether the command just given (any of the above) was dropped, not taken, and why;
    /// once (the next command's answer replaces it).
    fn dropped(&mut self) -> Option<Dropped> {
        None
    }
}
