// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The devices the player drives, as traits: the demuxer, the video decoder and the audio
//! sink (passthrough, or a decoder feeding LPCM). The Pi's implementations are in `hw`
//! (FFmpeg and ALSA); `fake` has test doubles, so the player's threads and their hand-offs
//! run on any machine.

use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

pub use tern_core::audio::Output;
use tern_core::chapters::Chapter;
use tern_core::hdr::{ContentLight, MasteringDisplay};
use tern_core::iec61937::{Codec, IdleFill};
use tern_core::mode::FrameRate;
use tern_core::noise::{IdleNoise, NOISE_SEED, NoiseFormat, PcmIdle};
use tern_core::pcm::{self, Downmix, PcmPlan};
use tern_core::settings::Settings;
use tern_core::status::{Decoding, Dynamic, Failure, FailureKind, SoftwareDecoding, Threading};
use tern_core::subtitle::{FontFile, SubImage, TextEvent, TextRenderer};
use tern_display::PrimeFrame;

use crate::soft::CatchUp;

/// Opens the PCM for a decoded `plan` with `open`; when the PCM refuses a multichannel
/// layout (the kernel's channel allocation, or the driver), once more as stereo
/// ([`pcm::retry_plan`]). Returns what opened and the plan it opened for.
pub fn open_pcm<T>(
    plan: &PcmPlan,
    mut open: impl FnMut(&PcmPlan) -> Result<T, MediaError>,
) -> Result<(T, PcmPlan), MediaError> {
    match open(plan) {
        Ok(t) => Ok((t, plan.clone())),
        Err(e) => match pcm::retry_plan(plan) {
            Some(stereo) => {
                eprintln!("media: the PCM refused {plan} ({e}); trying {stereo}");
                open(&stereo).map(|t| (t, stereo))
            }
            None => Err(e),
        },
    }
}

/// The idle fill a sink opened for `output` makes under `settings` (the setting for its
/// kind, as its wire takes it: `audio_idle_truehd` for TrueHD, `audio_idle` for the other
/// wires), and whether decoded audio's is noise (`audio_idle_pcm`). With keep-alive Off a sink
/// makes no idle fill, and the silence it makes up (a lead-in, a gap's fill) stays zeros.
pub fn idle_fill_for(settings: &Settings, output: &Output) -> (IdleFill, bool) {
    if !settings.audio_keep_alive.is_on() {
        return (IdleFill::Zeros, false);
    }
    match output {
        Output::Pass(w) if w.codec == Codec::TrueHd => (settings.audio_idle_truehd.on(w), false),
        Output::Pass(w) => (settings.audio_idle.on(w), false),
        Output::Pcm(_) => (IdleFill::Zeros, settings.audio_idle_pcm == PcmIdle::Noise),
    }
}

/// The noise a decoded sink idles on ([`PcmIdle::Noise`]), in the sample format its PCM
/// opened with (`bytes` a sample, `bits` of them significant): `Err` with the journal's line
/// for a format the noise has no exact level for, and the sink idles on zeros.
pub fn pcm_noise(bytes: usize, bits: u32) -> Result<IdleNoise, String> {
    NoiseFormat::of(bytes, bits)
        .map(|f| IdleNoise::new(NOISE_SEED, f))
        .ok_or_else(|| {
            format!(
                "low-level noise: no exact level for samples of {bits} bits in {bytes} bytes; the idle fill stays zeros"
            )
        })
}

/// A failure the player reports and survives (the file is closed, the screen restored).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaError {
    /// The words, for the journal and the status.
    pub text: String,
    /// What failed, when the place it came from knows (an open's, a read's); the player
    /// says for the rest.
    pub kind: Option<FailureKind>,
    /// The system's error number behind it, when there is one.
    pub errno: Option<i32>,
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for MediaError {}

impl MediaError {
    pub fn new(s: impl Into<String>) -> Self {
        MediaError {
            text: s.into(),
            kind: None,
            errno: None,
        }
    }

    /// A failure that says what failed.
    pub fn of(kind: FailureKind, errno: Option<i32>, s: impl Into<String>) -> Self {
        MediaError {
            text: s.into(),
            kind: Some(kind),
            errno,
        }
    }

    /// As `kind` when it doesn't say what failed.
    pub fn or_kind(mut self, kind: FailureKind) -> Self {
        self.kind.get_or_insert(kind);
        self
    }

    /// The failure it is, as `kind` when it doesn't say, in `text`'s words.
    pub fn failure(&self, kind: FailureKind, text: impl Into<String>) -> Failure {
        Failure::new(self.kind.unwrap_or(kind), self.errno, text)
    }
}

impl From<Failure> for MediaError {
    fn from(f: Failure) -> MediaError {
        MediaError::of(f.kind, f.errno, f.text)
    }
}

/// The system's error number in an FFmpeg error code (`AVERROR(e)` is `-e`); none for
/// FFmpeg's own codes (`AVERROR_INVALIDDATA` and the others are tags far below).
pub fn errno_of(code: i32) -> Option<i32> {
    (-4095..=-1).contains(&code).then_some(-code)
}

/// What a file that can't be opened is, by its FFmpeg error code: not there, there but not
/// readable (a system error), or not media (FFmpeg's own codes).
pub fn open_failure(code: i32) -> (FailureKind, Option<i32>) {
    const ENOENT: i32 = 2;
    const ENOTDIR: i32 = 20;
    match errno_of(code) {
        Some(e @ (ENOENT | ENOTDIR)) => (FailureKind::NotFound, Some(e)),
        Some(e) => (FailureKind::Unreadable, Some(e)),
        None => (FailureKind::NotMedia, None),
    }
}

/// What a video decoder that can't be opened is, by its FFmpeg error code: no decoder for
/// the stream's format (`AVERROR(ENOSYS)`, as the bindings say it, or FFmpeg's
/// `AVERROR_DECODER_NOT_FOUND`) is a format the player can't play; anything else (no memory,
/// parameters it won't take, the hardware block busy or missing, the codec's own open) is
/// the decoder failing, with the system's error number when the code carries one.
pub fn decoder_failure(code: i32) -> (FailureKind, Option<i32>) {
    const NO_DECODER: i32 = -38;
    const DECODER_NOT_FOUND: i32 = -1_128_613_112;
    match code {
        NO_DECODER | DECODER_NOT_FOUND => (FailureKind::VideoUnsupported, None),
        _ => (FailureKind::Decoder, errno_of(code)),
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
    /// The colour tags as the file gives them.
    pub colour: tern_core::colour::ColourTags,
}

/// An audio stream (tern-core's, where the choice among them is made).
pub use tern_core::audio::AudioStream;
/// A subtitle stream (tern-core's, as the audio).
pub use tern_core::subtitle::SubtitleStream;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaInfo {
    /// The container ("matroska,webm").
    pub format: String,
    /// File time of the start, in microseconds (positions count from here).
    pub start_us: i64,
    /// 0 when unknown.
    pub duration_us: i64,
    pub video: Option<VideoStream>,
    /// Every audio stream, in file order.
    pub audio: Vec<AudioStream>,
    /// Every subtitle stream, in file order.
    pub subtitles: Vec<SubtitleStream>,
    /// The chapters, on the player's timeline (from `start_us`), in any order; the player
    /// puts them in order (`tern_core::chapters::normalise`) and shares the list with the
    /// status.
    pub chapters: Arc<[Chapter]>,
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
    /// The stream coded this frame interlaced (shown woven unless `deinterlaced`).
    pub interlaced: bool,
    /// It came out of the deinterlacer, which gives a frame per field: the video runs at
    /// field rate.
    pub deinterlaced: bool,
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
    /// Reads only these streams from now on (and the subtitle stream [`Demuxer::select_subtitle`]
    /// keeps).
    fn select(&mut self, video: Option<usize>, audio: Option<usize>);
    /// Reads this subtitle stream too from now on (none: no subtitles).
    fn select_subtitle(&mut self, index: Option<usize>);
    /// The next packet of a selected stream; `None` at the end of the file.
    fn read(&mut self) -> Result<Option<(PacketMeta, Self::Packet)>, MediaError>;
    /// To the last key frame at or before `ts_us` (file time).
    fn seek(&mut self, ts_us: i64) -> Result<(), MediaError>;
    /// The fonts the file carries (Matroska attachments that are fonts), at most
    /// `tern_core::subtitle::MAX_FONTS` and `MAX_FONT_BYTES` in all.
    fn fonts(&mut self) -> Vec<FontFile> {
        Vec::new()
    }
}

/// A text subtitle file beside the media, read whole and decoded: what the text renderer
/// takes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExternalText {
    /// The decoder's ASS header (an ASS file's own; FFmpeg's default for the others).
    pub header: String,
    pub events: Vec<TextEvent>,
    /// The encoding the file was read in ("UTF-8", "Windows-1250").
    pub charset: &'static str,
}

/// What a subtitle packet decodes to.
#[derive(Clone, Debug, PartialEq)]
pub enum SubtitleEvent {
    /// A picture on the track's canvas, premultiplied and mapped for the output, shown from
    /// `start_us` to `end_us` (none: until the next event); no picture clears the screen
    /// from `start_us` (a PGS display set without objects, or nothing forced in it).
    Picture {
        start_us: i64,
        end_us: Option<i64>,
        image: Option<SubImage>,
    },
    /// A text event, for the text renderer.
    Text(TextEvent),
}

/// How the pictures of a subtitle stream are made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubtitleTarget {
    /// Only the pictures marked forced (forced-only mode on a full track).
    pub forced_only: bool,
    /// The video's and the output's dynamic range (`tern_core::subtitle::ColourMap`).
    pub video: Dynamic,
    pub output: Dynamic,
    /// The video's size in pixels (a VobSub stream without a `size:` takes its lines).
    pub video_size: (u32, u32),
}

/// A subtitle decoder (FFmpeg's, with `pkt_timebase` set, on the Pi).
pub trait SubtitleDecoder: Send {
    type Packet;
    /// Decodes one packet into the events it completes.
    fn decode(
        &mut self,
        pkt: &Self::Packet,
        meta: &PacketMeta,
        target: &SubtitleTarget,
    ) -> Result<Vec<SubtitleEvent>, MediaError>;
    /// Forgets what it holds (a seek).
    fn flush(&mut self);
    /// The ASS header a text stream's events refer to; empty for pictures.
    fn header(&self) -> String;
}

pub trait VideoDecoder: Send {
    type Packet;
    /// Sends a packet, or `None` to drain. `Ok(false)` when frames must be taken first.
    fn send(&mut self, pkt: Option<&Self::Packet>) -> Result<bool, MediaError>;
    fn receive(&mut self) -> Result<Received, MediaError>;
    fn flush(&mut self);
    /// The negotiated output, for the log.
    fn describe(&self) -> String;
    /// It decodes on the CPU (its frames copied into scanout buffers): late frames are
    /// dropped before they are queued, the catch-up levers apply, and a seek flushes it
    /// instead of opening a new one. A hardware decoder that fell back to software says so
    /// from its first software frame on.
    fn software(&self) -> bool {
        false
    }
    /// How it decodes, typed, for the status: hardware, or software with its decoder,
    /// threads, conversion and deinterlacing.
    fn decoding(&self) -> Decoding {
        if self.software() {
            Decoding::Software(SoftwareDecoding {
                decoder: String::new(),
                threads: 0,
                threading: Threading::Unknown,
                conversion: None,
                deinterlacing: false,
            })
        } else {
            Decoding::Hardware
        }
    }
    /// For the overlay: "hardware", or "software h264, 4 threads" (", bwdif" while it
    /// deinterlaces).
    fn label(&self) -> String {
        if self.software() {
            "software".into()
        } else {
            "hardware".into()
        }
    }
    /// How much work to skip to catch up with the clock (software decoders).
    fn catch_up(&mut self, _level: CatchUp) {}
    /// What it did, for the line at the end of a file (copy times, buffers); empty if
    /// nothing.
    fn stats(&self) -> String {
        String::new()
    }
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

/// The audio output: packs packets into IEC 61937 bursts (passthrough), or decodes them to
/// LPCM in the PCM's channel order (decoded), and writes the result to the HDMI PCM. The
/// player drives both the same way: one clock, one set of states.
pub trait AudioSink: Send {
    type Packet;
    /// The PCM's rate: the clock counts frames at it.
    fn rate(&self) -> u32;
    /// The PCM's channels.
    fn channels(&self) -> u8;
    /// Decoded to fewer channels than the stream has: from and to which layouts.
    fn downmix(&self) -> Option<Downmix>;
    /// Packs (or decodes) one packet; what it completes waits in the pending bytes. When the
    /// packet is taken, `silence` frames of silence (a lead-in, or a gap's fill) go before
    /// the bytes it produced, so what it completes plays after them; a refused packet adds
    /// none. Silence is zeros, or what the sink's idle fill makes silence of: low-level noise
    /// on decoded audio, empty MAT frames on TrueHD (whole bursts: rounded up for a lead-in,
    /// to the nearest for a gap's fill). The silent frames queued (`silence` rounded up to
    /// the wire's runs: 64 frames on HBR; to bursts as above).
    fn pack(&mut self, pkt: Self::Packet, silence: u64) -> Result<u64, MediaError>;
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

    // Keep-alive: the PCM runs on through a pause or a seek, fed with idle fill in the
    // stream's own format, so the sink never loses the stream. What is pending is a queue
    // of units, each starting on a boundary the stream may be cut at (a burst; any frame of
    // LPCM); idle fill and the stream's own audio are told apart, and only the latter is
    // media time. A sink that can't keeps the defaults: the player pauses and seeks as
    // before.

    /// Whether this sink can keep its PCM alive (it can take written frames back and make
    /// idle fill in its format).
    fn can_keep_alive(&self) -> bool {
        false
    }
    /// What its idle fill is, for the log ("pause bursts", "zeros", "empty MAT frames",
    /// "low-level noise").
    fn idle_name(&self) -> &'static str {
        "none"
    }
    /// Queues about `frames` of idle fill (whole idle periods) to go out next: before the
    /// stream's audio that waits, after the rest of a unit already partly written. Returns
    /// the frames queued.
    fn idle(&mut self, _frames: u64) -> u64 {
        0
    }
    /// The frames [`AudioSink::idle`] queues in multiples of (a pause burst's period in
    /// runs of 64 on HBR, a whole MAT burst of empty MAT frames, a frame of LPCM).
    fn idle_unit(&self) -> u64 {
        1
    }
    /// Whether the next write is idle fill (else it is the stream's own audio, or nothing).
    fn idle_first(&self) -> bool {
        false
    }
    /// Whether the next write finishes a unit already partly written (it can't be cut).
    fn front_started(&self) -> bool {
        false
    }
    /// Frames of the stream's own audio pending (packed, not written).
    fn real_pending_frames(&self) -> u64 {
        0
    }
    /// Takes written, unplayed frames back off the PCM's end, as many as it can while `keep`
    /// frames stay queued (or what the hardware may already hold, when more), to a unit
    /// boundary. The stream's own audio taken back waits again in front of what is pending
    /// when `replay` (a pause), else is dropped (a seek); idle fill is dropped. Returns the
    /// frames taken back and, of them, the stream's own.
    fn rewind(&mut self, _replay: bool, _keep: u64) -> Result<(u64, u64), SinkError> {
        Ok((0, 0))
    }
    /// Drops what is pending and starts a fresh packer, the PCM left running (a seek kept
    /// alive).
    fn restart_packer(&mut self) -> Result<(), MediaError> {
        Ok(())
    }
    /// Ends a keep-alive whose stream hasn't gone on yet (a seek that waits): the PCM is
    /// dropped and prepared, the idle fill goes, the stream's audio and the packer stay.
    fn stop_idle(&mut self) -> Result<(), MediaError> {
        self.reset()
    }
}

/// Opens files and makes decoders and sinks for them.
pub trait Backend: Send + Sync + 'static {
    type Packet: Send + 'static;
    type Params: Send + Sync + 'static;
    type Demuxer: Demuxer<Packet = Self::Packet, Params = Self::Params> + 'static;
    type Decoder: VideoDecoder<Packet = Self::Packet> + 'static;
    type Sink: AudioSink<Packet = Self::Packet> + 'static;
    type SubDecoder: SubtitleDecoder<Packet = Self::Packet> + 'static;
    fn open(&self, path: &Path) -> Result<Self::Demuxer, MediaError>;
    /// One language of a VobSub pair beside the film (its stream in the `.sub`:
    /// `tern_core::vobsub`), as a file with one subtitle stream, stream 0.
    fn open_vobsub(&self, idx: &Path, sub: &Path, stream: u8) -> Result<Self::Demuxer, MediaError>;
    /// A decoder for a subtitle stream.
    fn subtitle_decoder(&self, params: &Self::Params) -> Result<Self::SubDecoder, MediaError>;
    fn decoder(
        &self,
        params: &Self::Params,
        settings: &Settings,
    ) -> Result<Self::Decoder, MediaError>;
    /// Opens the HDMI PCM for `output`: a fresh open per file, so a passthrough file after a
    /// decoded one (or the reverse) gets its own channel status, rate and channels.
    fn sink(
        &self,
        params: &Self::Params,
        output: &Output,
        settings: &Settings,
    ) -> Result<Self::Sink, MediaError>;
    /// The sink's ELD bytes, read now.
    fn eld(&self, settings: &Settings) -> Result<Vec<u8>, MediaError>;
    /// The text renderer (one per player, lent to one file at a time); `None` when there is
    /// none (text subtitles then show nothing, and pictures are preferred).
    fn text_renderer(&self) -> Option<Box<dyn TextRenderer>> {
        None
    }
    /// Where the box keeps the subtitles got online: a folder per film in it
    /// (`tern_core::kept`).
    fn kept_subtitles(&self) -> &Path {
        Path::new(tern_core::kept::DIR)
    }
    /// A text subtitle file (`.srt`, `.ass`, `.ssa`, `.vtt`) read through
    /// `tern_core::readonly`, its text decoded (`tern_core::subfile::decode_text`, by
    /// `language`) and its events decoded.
    fn external_text(&self, path: &Path, _language: &str) -> Result<ExternalText, MediaError> {
        Err(MediaError::new(format!(
            "{}: no text subtitle reader",
            path.display()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tern_core::iec61937::wire_format;
    use tern_core::settings::KeepAlive;

    /// A decoded sink's noise is in the format its PCM opened with: for each format the Pi's
    /// sink can open (`alsa::Format`: S16, S32) every sample is one of that width and none is
    /// above the stated peak in it (S16: 1 LSB; S32: 74,390 LSB, -89.2 dBFS); for any other
    /// (24 bits in 4 bytes or in 3) no noise, and the line the journal gets.
    #[test]
    fn a_sinks_noise_is_in_its_pcms_format() {
        for (bytes, bits, peak) in [(2, 16, 1), (4, 32, 74_390)] {
            let Ok(mut n) = pcm_noise(bytes, bits) else {
                panic!("{bits} bits in {bytes} bytes: no noise");
            };
            assert_eq!((n.format().bytes(), n.format().bits()), (bytes, bits));
            let mut out = Vec::new();
            n.extend(&mut out, 200_000 * bytes);
            let xs: Vec<i32> = if bytes == 2 {
                let s = out.as_chunks::<2>().0;
                s.iter()
                    .map(|b| i32::from(i16::from_le_bytes(*b)))
                    .collect()
            } else {
                let s = out.as_chunks::<4>().0;
                s.iter().map(|b| i32::from_le_bytes(*b)).collect()
            };
            assert_eq!(xs.len(), 200_000);
            let top = xs.iter().map(|x| x.unsigned_abs()).max().unwrap_or(0);
            assert!(0 < top && top <= peak, "{bits} bits: {top} LSB");
        }
        for (bytes, bits) in [(4, 24), (3, 24)] {
            let why = pcm_noise(bytes, bits).err();
            assert!(
                why.as_deref()
                    .is_some_and(|w| w.contains("the idle fill stays zeros")),
                "{bits} bits in {bytes} bytes: {why:?}"
            );
        }
    }

    /// Each wire takes the idle fill set for its kind, empty MAT frames only on TrueHD; with
    /// keep-alive Off a sink makes up zeros only.
    #[test]
    fn a_sink_takes_the_idle_fill_set_for_its_kind() {
        let s = Settings {
            audio_idle: IdleFill::EmptyMat,
            audio_idle_truehd: IdleFill::EmptyMat,
            audio_idle_pcm: PcmIdle::Noise,
            ..Settings::default()
        };
        let pass = |c| Output::Pass(wire_format(c, 48000).unwrap());
        assert_eq!(
            idle_fill_for(&s, &pass(Codec::TrueHd)),
            (IdleFill::EmptyMat, false)
        );
        assert_eq!(
            idle_fill_for(&s, &pass(Codec::Ac3)),
            (IdleFill::PauseBursts, false)
        );
        let off = Settings {
            audio_keep_alive: KeepAlive::Off,
            ..s
        };
        assert_eq!(
            idle_fill_for(&off, &pass(Codec::TrueHd)),
            (IdleFill::Zeros, false)
        );
    }

    /// A file that can't be opened is told by FFmpeg's code: the system's error number for a
    /// file not there or not readable, FFmpeg's own codes for data it doesn't read as media.
    #[test]
    fn an_open_failure_says_what_the_file_is() {
        // AVERROR(ENOENT), AVERROR(ENOTDIR), AVERROR(EACCES), AVERROR(EIO)
        assert_eq!(open_failure(-2), (FailureKind::NotFound, Some(2)));
        assert_eq!(open_failure(-20), (FailureKind::NotFound, Some(20)));
        assert_eq!(open_failure(-13), (FailureKind::Unreadable, Some(13)));
        assert_eq!(open_failure(-5), (FailureKind::Unreadable, Some(5)));
        // AVERROR_INVALIDDATA (FFERRTAG 'I','N','D','A'), AVERROR_DEMUXER_NOT_FOUND, AVERROR_EOF
        for code in [-1_094_995_529, -1_296_385_272, -541_478_725] {
            assert_eq!(open_failure(code), (FailureKind::NotMedia, None), "{code}");
        }
        assert_eq!(errno_of(0), None);
        // a decoder: none for the format, or one that failed (with its number when it has one:
        // AVERROR(ENOMEM), AVERROR(EBUSY); AVERROR_INVALIDDATA has none)
        assert_eq!(decoder_failure(-38), (FailureKind::VideoUnsupported, None));
        assert_eq!(
            decoder_failure(-1_128_613_112),
            (FailureKind::VideoUnsupported, None)
        );
        assert_eq!(decoder_failure(-12), (FailureKind::Decoder, Some(12)));
        assert_eq!(decoder_failure(-16), (FailureKind::Decoder, Some(16)));
        assert_eq!(
            decoder_failure(-1_094_995_529),
            (FailureKind::Decoder, None)
        );
        assert_eq!(errno_of(-4095), Some(4095));
        assert_eq!(errno_of(-4096), None);
        // a failure keeps what it says, and takes the default only when it says nothing
        let e = MediaError::of(FailureKind::NotFound, Some(2), "gone");
        assert_eq!(
            e.failure(FailureKind::NotMedia, "x").kind,
            FailureKind::NotFound
        );
        let e = MediaError::new("odd").or_kind(FailureKind::NoVideo);
        assert_eq!(
            e.failure(FailureKind::Internal, "x").kind,
            FailureKind::NoVideo
        );
        let back: MediaError = Failure::new(FailureKind::Decoder, Some(5), "bad").into();
        assert_eq!(
            back.failure(FailureKind::Internal, "bad"),
            Failure::new(FailureKind::Decoder, Some(5), "bad")
        );
    }
}
