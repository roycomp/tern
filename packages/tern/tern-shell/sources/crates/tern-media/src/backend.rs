// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The devices the player drives, as traits: the demuxer, the video decoder and the audio
//! sink. The Pi's implementations are in `hw` (FFmpeg and ALSA); `fake` has test doubles, so
//! the player's threads and their hand-offs run on any machine.

use std::fmt;
use std::path::Path;
use std::time::Duration;

use tern_core::hdr::{ContentLight, MasteringDisplay};
use tern_core::iec61937::{Codec, WireFormat};
use tern_core::mode::FrameRate;
use tern_core::settings::Settings;
use tern_core::status::Dynamic;
use tern_display::PrimeFrame;

/// A failure the player reports and survives (the file is closed, the screen restored).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaError(pub String);

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MediaError {}

impl MediaError {
    pub fn new(s: impl Into<String>) -> Self {
        MediaError(s.into())
    }
}

/// The video stream as the file declares it.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoStream {
    pub index: usize,
    pub codec: String,
    pub hevc: bool,
    pub width: u32,
    pub height: u32,
    pub rate: FrameRate,
    pub bit_depth: u8,
    pub dynamic: Dynamic,
    pub mastering: Option<MasteringDisplay>,
    pub light: Option<ContentLight>,
    /// Dolby Vision configuration: profile × 100 + base-layer compatibility id.
    pub dovi: Option<u32>,
    pub sar: (u32, u32),
}

/// An audio stream.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioStream {
    pub index: usize,
    /// FFmpeg's codec name ("truehd", "aac").
    pub name: String,
    /// The codec when it can go out as IEC 61937.
    pub codec: Option<Codec>,
    pub rate: u32,
    pub channels: u8,
    pub atmos: bool,
    /// The file marks it as the default track.
    pub default: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaInfo {
    /// The container ("matroska,webm").
    pub format: String,
    /// File time of the start, in microseconds (positions count from here).
    pub start_us: i64,
    /// 0 when unknown.
    pub duration_us: i64,
    pub video: Option<VideoStream>,
    /// Every audio stream, best first (FFmpeg's pick, then file order).
    pub audio: Vec<AudioStream>,
}

/// A demuxed packet's timing, in microseconds of file time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PacketMeta {
    pub stream: usize,
    pub pts_us: Option<i64>,
    pub duration_us: i64,
    pub key: bool,
    pub size: usize,
}

/// A decoded frame, ready for the display.
pub struct Decoded {
    pub frame: Box<dyn PrimeFrame>,
    pub pts_us: Option<i64>,
    pub corrupt: bool,
    /// HDR side data on the frame (SEI), for files whose container has none.
    pub mastering: Option<MasteringDisplay>,
    pub light: Option<ContentLight>,
}

pub enum Received {
    Frame(Decoded),
    /// The decoder wants more input.
    Again,
    /// Drained after the end of the stream.
    Eof,
}

pub trait Demuxer: Send {
    type Packet: Send + 'static;
    type Params: Send + Sync + 'static;
    fn info(&self) -> &MediaInfo;
    /// What a decoder or packer for the stream starts from.
    fn params(&self, index: usize) -> Option<Self::Params>;
    /// Reads only these streams from now on.
    fn select(&mut self, video: Option<usize>, audio: Option<usize>);
    /// The next packet of a selected stream; `None` at the end of the file.
    fn read(&mut self) -> Result<Option<(PacketMeta, Self::Packet)>, MediaError>;
    /// To the last key frame at or before `ts_us` (file time).
    fn seek(&mut self, ts_us: i64) -> Result<(), MediaError>;
}

pub trait VideoDecoder: Send {
    type Packet;
    /// Sends a packet, or `None` to drain. `Ok(false)` when frames must be taken first.
    fn send(&mut self, pkt: Option<&Self::Packet>) -> Result<bool, MediaError>;
    fn receive(&mut self) -> Result<Received, MediaError>;
    fn flush(&mut self);
    /// The negotiated output, for the log.
    fn describe(&self) -> String;
}

/// One reading of the sink: its delay and the time that was true at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SinkStatus {
    pub running: bool,
    pub xrun: bool,
    pub delay_frames: i64,
    pub avail_frames: u64,
    /// `CLOCK_MONOTONIC` µs, 0 when unknown.
    pub tstamp_us: i64,
}

/// A write that failed: an underrun is recovered and counted, anything else ends the audio.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SinkError {
    Underrun,
    Fatal(String),
}

impl fmt::Display for SinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SinkError::Underrun => f.write_str("underrun"),
            SinkError::Fatal(s) => f.write_str(s),
        }
    }
}

/// The passthrough path: packs packets into IEC 61937 bursts and writes them to the HDMI PCM.
pub trait AudioSink: Send {
    type Packet;
    fn wire(&self) -> WireFormat;
    /// Packs one packet; completed bursts wait in the pending bytes. When the packet is
    /// taken, `silence` zero frames (a lead-in, or a gap's fill) go before the bytes it
    /// produced, so the burst it completes plays after them; a refused packet adds none.
    fn pack(&mut self, pkt: Self::Packet, silence: u64) -> Result<(), MediaError>;
    fn pending_bytes(&self) -> usize;
    /// Writes pending bytes without blocking: the frames the PCM took (0 when it is full).
    fn write(&mut self) -> Result<usize, SinkError>;
    /// Starts the PCM; `Underrun` when it has nothing to play (fill and start again).
    fn start(&mut self) -> Result<(), SinkError>;
    fn status(&mut self) -> Result<SinkStatus, SinkError>;
    /// Pauses or resumes in the hardware; `Ok(false)` when it can't (the caller drops instead).
    fn pause(&mut self, on: bool) -> Result<bool, MediaError>;
    /// Drops what is buffered and pending, prepares the PCM and starts a fresh packer.
    fn reset(&mut self) -> Result<(), MediaError>;
    /// Prepares again after an underrun or suspend.
    fn recover(&mut self) -> Result<(), MediaError>;
    /// Waits until the PCM can take a period, at most `timeout`.
    fn wait(&mut self, timeout: Duration);
    fn period_frames(&self) -> u64;
    fn buffer_frames(&self) -> u64;
    fn describe(&self) -> String;
}

/// Opens files and makes decoders and sinks for them.
pub trait Backend: Send + Sync + 'static {
    type Packet: Send + 'static;
    type Params: Send + Sync + 'static;
    type Demuxer: Demuxer<Packet = Self::Packet, Params = Self::Params> + 'static;
    type Decoder: VideoDecoder<Packet = Self::Packet> + 'static;
    type Sink: AudioSink<Packet = Self::Packet> + 'static;
    fn open(&self, path: &Path) -> Result<Self::Demuxer, MediaError>;
    fn decoder(
        &self,
        params: &Self::Params,
        settings: &Settings,
    ) -> Result<Self::Decoder, MediaError>;
    fn sink(
        &self,
        params: &Self::Params,
        wire: &WireFormat,
        settings: &Settings,
    ) -> Result<Self::Sink, MediaError>;
    /// The sink's ELD bytes, read now.
    fn eld(&self, settings: &Settings) -> Result<Vec<u8>, MediaError>;
}
