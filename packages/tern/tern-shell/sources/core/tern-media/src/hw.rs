// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The Pi's backend: FFmpeg's demuxer; its HEVC decoder with the V4L2 request hwaccel
//! (DRM PRIME frames, shown as they are) and its software decoders for everything else
//! (frames copied, or converted by libswscale, into DMA-heap scanout buffers; interlaced ones
//! through `bwdif`); FFmpeg's `spdif` muxer or its audio decoders with libswresample, and
//! ALSA's HDMI PCM. Safe code over `ff` and `alsa`.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::io::Read as _;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tern_core::chapters::Chapter;
use tern_core::iec61937::{self, Codec, Eld, IdleFill, WireFormat};
use tern_core::mode::FrameRate;
use tern_core::noise::{IdleNoise, PcmIdle};
use tern_core::pcm::Downmix;
use tern_core::pcm::{self, FrameKind, PcmPlan, Priming, Speaker};
use tern_core::readonly::MediaFile;
use tern_core::settings::{AudioPause, Settings, VideoDecoder as DecoderChoice};
use tern_core::status::{Conversion, Decoding, Dynamic, FailureKind, SoftwareDecoding};
use tern_core::subfile;
use tern_core::subtitle::{
    BitmapRect, ColourMap, FontFile, MAX_FONT_BYTES, MAX_FONTS, MAX_PICTURE, MAX_TEXT_EVENTS,
    PaletteSource, TextEvent, TextRenderer, compose, is_font, picture_size,
};
use tern_core::vobsub;
use tern_display::formats::{self, Layout};
use tern_display::scanout::{Allocator as _, DmaHeap, FrameMeta, Pool};
use tern_display::{
    Display, Holdable, PrimeDesc, PrimeFrame, PrimeObject, PrimePlane, TAP_HOLD, tap_extra_frames,
};

use crate::alsa::{self, PcmState};
use crate::ass;
use crate::backend::*;
use crate::ff;
use crate::outbox::{self, Outbox};
use crate::soft::{self, CatchUp, ColorTags, DecodeTimes, FramePath, Matrix};

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("media: {}", format!($($arg)*)) };
}

fn merr(e: impl std::fmt::Display) -> MediaError {
    MediaError::new(e.to_string())
}

/// An FFmpeg error opening a file: what the file is by its code (not there, not readable,
/// not media) and the system's error number when the code carries one.
fn open_err(e: ff::FfError) -> MediaError {
    let (kind, errno) = crate::backend::open_failure(e.code);
    MediaError::of(kind, errno, e.to_string())
}

/// An FFmpeg error opening a video decoder: none for the format, or the decoder failing
/// ([`crate::backend::decoder_failure`]).
fn dec_err(e: ff::FfError) -> MediaError {
    let (kind, errno) = crate::backend::decoder_failure(e.code);
    MediaError::of(kind, errno, e.to_string())
}

/// An FFmpeg error reading a file: a read error, with the system's error number when the
/// code carries one (a share gone: `EIO`, `EHOSTDOWN`).
fn read_err(e: ff::FfError) -> MediaError {
    let errno = crate::backend::errno_of(e.code);
    MediaError::of(FailureKind::Unreadable, errno, e.to_string())
}

/// Times beyond this (about 285 years) are taken as broken: sums of them can't overflow.
const MAX_TIME_US: i128 = 1 << 53;

/// Stream time to microseconds; `None` without a time or beyond [`MAX_TIME_US`].
fn to_us(ts: i64, tb: (i32, i32)) -> Option<i64> {
    if ts == ff::consts().nopts || tb.1 <= 0 {
        return None;
    }
    let us = i128::from(ts) * i128::from(tb.0) * 1_000_000 / i128::from(tb.1);
    if us.abs() >= MAX_TIME_US {
        return None;
    }
    i64::try_from(us).ok()
}

pub struct HwBackend {
    hw: Option<Arc<ff::HwDevice>>,
    display: Arc<Display>,
    /// The formats the video plane takes LINEAR (software frames' buffers).
    plane_formats: Arc<Vec<u32>>,
    /// libass, one library and renderer for the player, lent to one file at a time.
    ass: ass::EngineSlot,
}

/// The codecs Tern decodes in software, by FFmpeg's codec name, for the log and the probe.
const SOFT_CODECS: [&str; 11] = [
    "h264",
    "vc1",
    "wmv3",
    "mpeg2video",
    "mpeg1video",
    "mpeg4",
    "msmpeg4v3",
    "vp8",
    "vp9",
    "av1",
    "hevc",
];

/// "h264 (frame+slice threads), vc1 (one thread), …, av1: libdav1d (its own threads)".
fn soft_decoders() -> String {
    SOFT_CODECS
        .iter()
        .map(|name| {
            let id = ff::codec_id(name);
            match ff::soft_decoder(id) {
                Some((dec, caps)) => {
                    let threads = match caps & 7 {
                        0 => "one thread",
                        1 => "frame threads",
                        2 => "slice threads",
                        3 => "frame+slice threads",
                        _ => "its own threads",
                    };
                    if dec == *name {
                        format!("{name} ({threads})")
                    } else {
                        format!("{name}: {dec} ({threads})")
                    }
                }
                None => format!("{name}: none"),
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

impl HwBackend {
    /// Checks the FFmpeg shim and makes the DRM device context the hardware decoder needs;
    /// software frames go to `display`'s video plane.
    pub fn new(settings: &Settings, display: Arc<Display>) -> Result<HwBackend, MediaError> {
        ff::init(&settings.ffmpeg_log).map_err(MediaError::new)?;
        log!("software decoders: {}", soft_decoders());
        log!(
            "deinterlacing: {}",
            if !settings.deinterlace {
                "off (TERN_DEINTERLACE=0): interlaced frames are shown woven"
            } else if ff::has_bwdif() {
                "bwdif (libavfilter), a frame per field"
            } else {
                "no bwdif in libavfilter: interlaced frames are shown woven"
            }
        );
        let plane_formats: Vec<u32> = display
            .video_plane_formats()
            .iter()
            .filter(|f| f.modifiers.is_empty() || f.modifiers.contains(&formats::MOD_LINEAR))
            .map(|f| f.format)
            .collect();
        match ff::hevc_drm_hwaccel() {
            1 => log!("FFmpeg's HEVC decoder has a DRM PRIME hardware path (V4L2 request)"),
            0 => log!("FFmpeg's HEVC decoder has no DRM hardware path: HEVC won't play"),
            _ => log!("FFmpeg has no HEVC decoder"),
        }
        let hw = match ff::HwDevice::drm(settings.hw_device.as_deref()) {
            Ok(h) => {
                log!(
                    "DRM hw device context on {}",
                    settings
                        .hw_device
                        .as_deref()
                        .unwrap_or("no node (format filter only)")
                );
                Some(Arc::new(h))
            }
            Err(e) => {
                log!(
                    "no DRM hw device context ({e}): the hardware decoder will refuse every format"
                );
                None
            }
        };
        Ok(HwBackend {
            hw,
            display,
            plane_formats: Arc::new(plane_formats),
            ass: Arc::new(Mutex::new(None)),
        })
    }
}

/// Whether the Pi's HEVC block takes a stream of this pixel format: Main and Main 10, 4:2:0,
/// full range (`yuvj420p`) too (rpi-hevc-dec; FFmpeg offers it the same hwaccels as yuv420p);
/// an unknown format is tried (get_format falls back if it isn't).
fn hevc_hardware_format(format: i32) -> bool {
    format < 0
        || ff::pix_kind(format)
            .is_none_or(|p| matches!(p.kind(), soft::PixFmt::Yuv420p | soft::PixFmt::Yuv420p10))
}

impl Backend for HwBackend {
    type Packet = ff::Packet;
    type Params = Arc<ff::Params>;
    type Demuxer = HwSource;
    type Decoder = HwDecoder;
    type Sink = HwSink;
    type SubDecoder = HwSubDecoder;

    fn open(&self, path: &Path) -> Result<HwSource, MediaError> {
        HwDemuxer::open(path).map(|d| HwSource::File(Box::new(d)))
    }

    fn open_vobsub(&self, idx: &Path, sub: &Path, stream: u8) -> Result<HwSource, MediaError> {
        VobSubSource::open(idx, sub, stream).map(|d| HwSource::VobSub(Box::new(d)))
    }

    fn subtitle_decoder(&self, params: &Arc<ff::Params>) -> Result<HwSubDecoder, MediaError> {
        Ok(HwSubDecoder {
            dec: ff::SubDecoder::open(params).map_err(merr)?,
            name: ff::codec_name(params.info.codec_id),
            tb: (params.info.tb_num, params.info.tb_den),
            said_no_time: false,
            said_large: false,
        })
    }

    fn decoder(
        &self,
        params: &Arc<ff::Params>,
        settings: &Settings,
    ) -> Result<HwDecoder, MediaError> {
        let i = &params.info;
        let hevc = i.codec_id == ff::consts().codec_hevc;
        let hardware = if !hevc {
            None
        } else if settings.video_decoder == DecoderChoice::Software {
            Some("TERN_VIDEO_DECODER=software")
        } else if self.hw.is_none() || ff::hevc_drm_hwaccel() != 1 {
            Some("no hardware path in FFmpeg")
        } else if !hevc_hardware_format(i.format) {
            Some("a format the Pi's HEVC block doesn't decode")
        } else {
            None
        };
        let rate = if i.avg_num > 0 && i.avg_den > 0 {
            (i.avg_num as u32, i.avg_den as u32)
        } else if i.guess_num > 0 && i.guess_den > 0 {
            (i.guess_num as u32, i.guess_den as u32)
        } else {
            (25, 1)
        };
        let out = SoftOutput::new(self, settings, rate);
        // a UI with the video tap on may hold TAP_HOLD frames past their time on screen: the
        // hardware decoder has as many more (rpi-ffmpeg's v4l2_request_hevc.c makes
        // reordering + threads + extra_hw_frames capture slots, a fixed pool)
        let tap_room = hevc && hardware.is_none() && self.display.tap_wanted();
        let extra = tap_extra_frames(settings.extra_hw_frames, tap_room);
        let common = |dec, soft_name: Option<String>, threads| HwDecoder {
            dec,
            tb: (i.tb_num, i.tb_den),
            threads,
            extra,
            tap_room,
            sar: (i.sar_num, i.sar_den),
            full_range: ff::pix_kind(i.format).is_some_and(|p| p.jpeg != 0),
            soft_name,
            fell_back: false,
            nomem_logged: false,
            out,
        };
        if hevc && hardware.is_none() {
            // each hardware decoder takes its frames from CMA: what is left says whether
            // seeks leave buffers behind (the Pi ran out after a run of quick seeks)
            if let Some((free, total)) = crate::cma::kib() {
                log!(
                    "HEVC decoder opens with {} of {} MiB of CMA free",
                    free / 1024,
                    total / 1024
                );
            }
            if tap_room {
                log!("HEVC decoder: {TAP_HOLD} frames more for the video tap");
            }
            let dec = ff::Decoder::open(params, self.hw.as_deref(), settings.decode_threads, extra)
                .map_err(dec_err)?;
            return Ok(common(dec, None, settings.decode_threads));
        }
        if let Some(why) = hardware {
            log!("HEVC ({}) in software: {why}", ff::pix_fmt_name(i.format));
        }
        let (dec, name) = ff::Decoder::open_soft(params, settings.soft_threads).map_err(dec_err)?;
        Ok(common(dec, Some(name), settings.soft_threads))
    }

    fn sink(
        &self,
        params: &Arc<ff::Params>,
        output: &Output,
        settings: &Settings,
    ) -> Result<HwSink, MediaError> {
        let open = |device: &str, rate: u32, channels: u8, format| {
            alsa::Pcm::open(
                device,
                rate,
                u32::from(channels),
                format,
                settings.audio_buffer,
                settings.audio_periods,
            )
        };
        let (pcm, packer, rate, channels, downmix, what) = match output {
            Output::Pass(wire) => {
                let device = wire.alsa_device(&settings.alsa_device);
                let pcm =
                    open(&device, wire.rate, wire.channels, alsa::Format::S16).map_err(merr)?;
                let spdif = ff::Spdif::new(params, wire.dtshd_rate).map_err(merr)?;
                let packer = Packer::Spdif {
                    spdif,
                    wire: *wire,
                    burst_logged: false,
                };
                (
                    pcm,
                    packer,
                    wire.rate,
                    wire.channels,
                    None,
                    wire.to_string(),
                )
            }
            Output::Pcm(plan) => {
                let codec = ff::codec_name(params.info.codec_id);
                let options = pcm::decoder_options(&codec, settings.audio_drc);
                let (dec, unknown) = ff::Decoder::open_audio(params, &options).map_err(merr)?;
                log!(
                    "audio decoder {codec}: {}{}",
                    if options.is_empty() {
                        "FFmpeg's defaults".to_string()
                    } else {
                        options
                            .iter()
                            .map(|(k, v)| format!("{k}={v}"))
                            .collect::<Vec<_>>()
                            .join(" ")
                    },
                    if unknown.is_empty() {
                        String::new()
                    } else {
                        format!(" (not known to it: {})", unknown.join(", "))
                    }
                );
                let (mut pcm, plan) = open_pcm(plan, |p| {
                    open(
                        &p.alsa_device(&settings.alsa_device),
                        p.rate,
                        p.channels,
                        alsa::Format::S32,
                    )
                    .map_err(merr)
                })?;
                let read_back = pcm.chmap();
                let (order, why) = pcm::routing(&plan, read_back.as_deref());
                log!("decoded audio: {plan}; {why}");
                // the noise in the format the PCM opened with, or none (zeros, said once)
                let noise = match idle_fill_for(settings, output).1 {
                    true => {
                        let f = pcm.config.format;
                        pcm_noise(f.bytes(), f.bits())
                            .map_err(|why| log!("{why}"))
                            .ok()
                    }
                    false => None,
                };
                let what = plan.to_string();
                let (rate, channels, downmix) = (plan.rate, plan.channels, plan.mix);
                let packer = Packer::Pcm(Box::new(PcmDecoder {
                    dec,
                    plan,
                    order,
                    tb: (params.info.tb_num, params.info.tb_den),
                    swr: None,
                    refused: None,
                    priming: Priming::default(),
                    noise,
                }));
                (pcm, packer, rate, channels, downmix, what)
            }
        };
        let frame_bytes = usize::from(channels.max(1)) * pcm.config.format.bytes();
        Ok(HwSink {
            packer,
            params: params.clone(),
            rate,
            channels,
            downmix,
            what,
            frame_bytes,
            // written units kept for a rewind: the PCM's buffer and a burst
            out: Outbox::new(frame_bytes, pcm.config.buffer_frames.saturating_mul(2)),
            idle: idle_fill_for(settings, output).0,
            lead_in: true,
            scratch: Vec::with_capacity(64 * 1024),
            pcm,
            last_err: None,
            hw_pause: settings.audio_pause == AudioPause::Auto,
        })
    }

    fn text_renderer(&self) -> Option<Box<dyn TextRenderer>> {
        ass::AssText::new(self.ass.clone()).map(|t| Box::new(t) as Box<dyn TextRenderer>)
    }

    /// The file read whole (read-only, at most `subfile::MAX_TEXT_BYTES`), its text decoded
    /// to UTF-8, then demuxed from memory and each packet decoded by FFmpeg's decoder for
    /// it, as an embedded stream's would be.
    fn external_text(&self, path: &Path, language: &str) -> Result<ExternalText, MediaError> {
        let mut f = MediaFile::open(path).map_err(merr)?;
        let mut bytes = Vec::new();
        f.by_ref()
            .take(subfile::MAX_TEXT_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(merr)?;
        if bytes.len() as u64 > subfile::MAX_TEXT_BYTES {
            return Err(MediaError::new(format!(
                "larger than {} MB",
                subfile::MAX_TEXT_BYTES >> 20
            )));
        }
        let (text, charset) = subfile::decode_text(&bytes, language);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let format = subfile::text_demuxer(&name)
            .ok_or_else(|| MediaError::new("not a text subtitle file by its name"))?;
        let mut input = ff::Input::open_memory(&name, format, text.as_bytes()).map_err(merr)?;
        let c = ff::consts();
        let stream = input
            .streams()
            .into_iter()
            .find(|s| s.codec_type == c.media_subtitle)
            .ok_or_else(|| MediaError::new("no subtitle stream in it"))?;
        let index = stream.index as usize;
        let params = input
            .params(index)
            .ok_or_else(|| MediaError::new("no codec parameters"))?;
        let tb = (params.info.tb_num, params.info.tb_den);
        let mut dec = ff::SubDecoder::open(&params).map_err(merr)?;
        let header = dec.header();
        let mut events = Vec::new();
        let mut errors = 0u32;
        while let Some(pkt) = input.read().map_err(merr)? {
            let i = pkt.info();
            if i.stream_index as usize != index {
                continue;
            }
            if events.len() >= MAX_TEXT_EVENTS {
                log!("{name}: more than {MAX_TEXT_EVENTS} events, the rest left out");
                break;
            }
            let info = match dec.decode(&pkt) {
                Ok(Some(info)) => info,
                Ok(None) => continue,
                Err(_) => {
                    errors += 1;
                    continue;
                }
            };
            let pts = if info.pts != c.nopts && i128::from(info.pts).abs() < MAX_TIME_US {
                Some(info.pts)
            } else {
                to_us(i.pts, tb)
            };
            let Some(pts) = pts else {
                continue;
            };
            let start = pts.saturating_add(i64::from(info.start_ms) * 1000);
            let end = (info.end_ms != u32::MAX && info.end_ms > info.start_ms)
                .then(|| pts.saturating_add(i64::from(info.end_ms) * 1000));
            for r in dec.rects() {
                if let ff::SubRect::Ass(ass) = r {
                    events.push(
                        TextEvent {
                            start_us: start,
                            end_us: end,
                            ass,
                        }
                        .bounded(),
                    );
                }
            }
        }
        if errors > 0 {
            log!("{name}: {errors} event(s) FFmpeg couldn't decode, left out");
        }
        Ok(ExternalText {
            header,
            events,
            charset,
        })
    }

    fn eld(&self, settings: &Settings) -> Result<Vec<u8>, MediaError> {
        alsa::read_eld(&settings.alsa_card).map_err(merr)
    }
}

/// Where packets come from: a file FFmpeg demuxes, or a VobSub pair Tern reads itself.
pub enum HwSource {
    File(Box<HwDemuxer>),
    VobSub(Box<VobSubSource>),
}

impl Demuxer for HwSource {
    type Packet = ff::Packet;
    type Params = Arc<ff::Params>;

    fn info(&self) -> &MediaInfo {
        match self {
            HwSource::File(d) => d.info(),
            HwSource::VobSub(d) => &d.info,
        }
    }

    fn params(&self, index: usize) -> Option<Arc<ff::Params>> {
        match self {
            HwSource::File(d) => d.params(index),
            HwSource::VobSub(d) => (index == 0).then(|| d.params.clone()),
        }
    }

    fn select(&mut self, video: Option<usize>, audio: Option<usize>) {
        if let HwSource::File(d) = self {
            d.select(video, audio);
        }
    }

    fn select_subtitle(&mut self, index: Option<usize>) {
        if let HwSource::File(d) = self {
            d.select_subtitle(index);
        }
    }

    fn read(&mut self) -> Result<Option<(PacketMeta, ff::Packet)>, MediaError> {
        match self {
            HwSource::File(d) => d.read(),
            HwSource::VobSub(d) => d.read(),
        }
    }

    fn seek(&mut self, ts_us: i64) -> Result<(), MediaError> {
        match self {
            HwSource::File(d) => d.seek(ts_us),
            HwSource::VobSub(d) => {
                d.pictures.seek(ts_us);
                Ok(())
            }
        }
    }

    fn fonts(&mut self) -> Vec<FontFile> {
        match self {
            HwSource::File(d) => d.fonts(),
            HwSource::VobSub(_) => Vec::new(),
        }
    }
}

/// One language of a VobSub pair beside the film (`tern_core::vobsub`): its pictures as the
/// packets of one stream, with the `.idx`'s header as the decoder's extradata.
pub struct VobSubSource {
    pictures: vobsub::Pictures<MediaFile>,
    params: Arc<ff::Params>,
    info: MediaInfo,
    said_missing: bool,
}

impl VobSubSource {
    fn open(idx: &Path, sub: &Path, stream: u8) -> Result<VobSubSource, MediaError> {
        const CODEC: &str = "dvd_subtitle";
        let (header, pictures) = vobsub::open(idx, sub, stream).map_err(merr)?;
        let params = ff::Params::subtitle(CODEC, header.as_bytes()).map_err(merr)?;
        Ok(VobSubSource {
            pictures,
            params: Arc::new(params),
            info: MediaInfo {
                format: "vobsub".into(),
                subtitles: vec![SubtitleStream {
                    name: CODEC.into(),
                    decodable: true,
                    ..SubtitleStream::default()
                }],
                ..MediaInfo::default()
            },
            said_missing: false,
        })
    }

    fn read(&mut self) -> Result<Option<(PacketMeta, ff::Packet)>, MediaError> {
        let next = self.pictures.read().map_err(merr)?;
        if self.pictures.missing > 0 && !self.said_missing {
            self.said_missing = true;
            log!("VobSub: a picture isn't where the .idx says: left out (said once)");
        }
        let Some((pts, data)) = next else {
            return Ok(None);
        };
        let pkt = ff::Packet::with_data(&data, pts).map_err(merr)?;
        let meta = PacketMeta {
            stream: 0,
            pts_us: Some(pts),
            duration_us: 0,
            key: true,
            size: data.len(),
        };
        Ok(Some((meta, pkt)))
    }
}

pub struct HwDemuxer {
    input: ff::Input,
    info: MediaInfo,
    tbs: Vec<(usize, (i32, i32))>,
    selected: (Option<usize>, Option<usize>),
    subtitle: Option<usize>,
}

fn bit_depth(s: &ff::StreamInfo) -> u8 {
    if s.bits_per_raw_sample > 0 {
        return s.bits_per_raw_sample.clamp(1, 16) as u8;
    }
    let name = ff::pix_fmt_name(s.format);
    if name.contains("12") {
        12
    } else if name.contains("10") {
        10
    } else {
        8
    }
}

fn audio_codec(s: &ff::StreamInfo) -> Option<Codec> {
    let c = ff::consts();
    let id = s.codec_id;
    if id == c.codec_ac3 {
        Some(Codec::Ac3)
    } else if id == c.codec_eac3 {
        Some(Codec::Eac3)
    } else if id == c.codec_truehd {
        Some(Codec::TrueHd)
    } else if id == c.codec_dts {
        let p = s.profile;
        if p == c.profile_dts_express {
            // LBR only, no core: the spdif muxer refuses its frames; it is decoded
            None
        } else if p == c.profile_dts_hd_ma
            || p == c.profile_dts_hd_ma_x
            || p == c.profile_dts_hd_ma_x_imax
        {
            Some(Codec::DtsHd { hd_ma: true })
        } else if p == c.profile_dts_hd_hra {
            Some(Codec::DtsHd { hd_ma: false })
        } else {
            Some(Codec::Dts)
        }
    } else {
        None
    }
}

/// A file's facts (`crate::probe`): opened as the player opens it, the profiles read, and
/// the video's first packets looked through for HDR10+.
pub(crate) fn probe_file(
    path: &Path,
) -> Result<crate::probe::FileFacts, crate::probe::ProbeFailure> {
    use crate::probe::{PROBE_PACKETS, PROBE_READS, ProbeFailure, hevc_has_hdr10_plus};
    let c = ff::ready().map_err(|e| {
        log!("library: no FFmpeg for a probe: {e}");
        ProbeFailure::NoProbe
    })?;
    let mut d = HwDemuxer::open(path).map_err(|e| match e.kind {
        Some(FailureKind::NotFound) => ProbeFailure::NotFound,
        Some(FailureKind::NotMedia) => ProbeFailure::NotMedia,
        _ => ProbeFailure::Unreadable,
    })?;
    let streams = d.input.streams();
    let video = d.info.video.as_ref().map(|v| (v.index, v.hevc));
    let of = |i: usize| streams.iter().find(|s| s.index as usize == i);
    let video_profile = video
        .and_then(|(i, _)| of(i))
        .and_then(|s| ff::profile_name(s.codec_id, s.profile));
    let dovi_level = video
        .and_then(|(i, _)| d.input.params(i))
        .and_then(|p| p.dovi_level());
    let dts_x = streams
        .iter()
        .filter(|s| {
            s.codec_type == c.media_audio
                && (s.profile == c.profile_dts_hd_ma_x || s.profile == c.profile_dts_hd_ma_x_imax)
        })
        .map(|s| s.index as usize)
        .collect();
    let mut hdr10_plus = false;
    if let Some((index, hevc)) = video {
        d.select(Some(index), None);
        let (mut seen, mut reads) = (0, 0);
        while seen < PROBE_PACKETS && reads < PROBE_READS {
            reads += 1;
            // the end, or a read error: what was found is the answer
            let Ok(Some(pkt)) = d.input.read() else {
                break;
            };
            if pkt.info().stream_index.max(0) as usize != index {
                continue;
            }
            seen += 1;
            if pkt.has_hdr10_plus() || (hevc && hevc_has_hdr10_plus(pkt.data())) {
                hdr10_plus = true;
                break;
            }
        }
    }
    Ok(crate::probe::FileFacts {
        media: d.info.clone(),
        video_profile,
        dovi_level,
        hdr10_plus,
        dts_x,
    })
}

impl HwDemuxer {
    fn open(path: &Path) -> Result<HwDemuxer, MediaError> {
        let input = ff::Input::open(path).map_err(open_err)?;
        let c = ff::consts();
        let streams = input.streams();
        let format = input.format_name();
        let (dur, start) = input.duration_start();
        let tbs = streams
            .iter()
            .map(|s| (s.index as usize, (s.tb_num, s.tb_den)))
            .collect();
        let video = input
            .best_stream(c.media_video)
            .and_then(|i| streams.iter().find(|s| s.index as usize == i))
            .map(|s| {
                let par = input.params(s.index as usize);
                let mkv = format.contains("matroska");
                let rate = if (mkv || s.guess_num <= 0) && s.avg_num > 0 && s.avg_den > 0 {
                    FrameRate::new(s.avg_num as u32, s.avg_den as u32)
                } else if s.guess_num > 0 && s.guess_den > 0 {
                    FrameRate::new(s.guess_num as u32, s.guess_den as u32)
                } else {
                    log!("no frame rate in the file: assuming 24000/1001");
                    FrameRate::new(24000, 1001)
                };
                VideoStream {
                    index: s.index as usize,
                    codec: ff::codec_name(s.codec_id),
                    hevc: s.codec_id == c.codec_hevc,
                    width: s.width.max(0) as u32,
                    height: s.height.max(0) as u32,
                    rate,
                    bit_depth: bit_depth(s),
                    dynamic: if s.color_trc == c.trc_pq {
                        Dynamic::Hdr10
                    } else if s.color_trc == c.trc_hlg {
                        Dynamic::Hlg
                    } else {
                        Dynamic::Sdr
                    },
                    mastering: par.as_ref().and_then(|p| p.mastering()),
                    light: par.as_ref().and_then(|p| p.content_light()),
                    dovi: par.as_ref().and_then(|p| p.dovi()),
                    sar: if s.sar_num > 0 && s.sar_den > 0 {
                        (s.sar_num as u32, s.sar_den as u32)
                    } else {
                        (1, 1)
                    },
                    colour: tern_core::colour::ColourTags::from_codes(
                        s.color_primaries,
                        s.color_trc,
                        s.color_space,
                        s.color_range,
                    ),
                }
            });
        let audio: Vec<AudioStream> = streams
            .iter()
            .filter(|s| s.codec_type == c.media_audio)
            .map(|s| {
                let codec = audio_codec(s);
                let index = s.index as usize;
                let has = |flag: i32| s.disposition & flag != 0;
                AudioStream {
                    index,
                    name: ff::codec_name(s.codec_id),
                    codec,
                    decodable: ff::has_decoder(s.codec_id),
                    rate: s.sample_rate.max(0) as u32,
                    channels: s.channels.clamp(0, 255) as u8,
                    channel_mask: s.ch_mask,
                    atmos: (codec == Some(Codec::Eac3) && s.profile == c.profile_eac3_atmos)
                        || (codec == Some(Codec::TrueHd) && s.profile == c.profile_truehd_atmos),
                    default: has(c.disposition_default),
                    language: input.stream_tag(index, c"language").unwrap_or_default(),
                    title: input.stream_tag(index, c"title").unwrap_or_default(),
                    commentary: has(c.disposition_comment),
                    descriptions: has(c.disposition_descriptions),
                    hearing_impaired: has(c.disposition_hearing_impaired),
                    visual_impaired: has(c.disposition_visual_impaired),
                }
            })
            .collect();
        let subtitles: Vec<SubtitleStream> = streams
            .iter()
            .filter(|s| s.codec_type == c.media_subtitle)
            .map(|s| {
                let index = s.index as usize;
                let has = |flag: i32| s.disposition & flag != 0;
                SubtitleStream {
                    index,
                    name: ff::codec_name(s.codec_id),
                    decodable: ff::has_decoder(s.codec_id),
                    language: input.stream_tag(index, c"language").unwrap_or_default(),
                    title: input.stream_tag(index, c"title").unwrap_or_default(),
                    default: has(c.disposition_default),
                    forced: has(c.disposition_forced),
                    hearing_impaired: has(c.disposition_hearing_impaired),
                    external: false,
                    online: false,
                }
            })
            .collect();
        let file_start = if start == c.nopts { 0 } else { start };
        let chapters = input
            .chapters()
            .into_iter()
            .map(|(start_us, title)| Chapter {
                start: Duration::from_micros(start_us.saturating_sub(file_start).max(0) as u64),
                title,
            })
            .collect::<Arc<[Chapter]>>();
        Ok(HwDemuxer {
            input,
            info: MediaInfo {
                format,
                start_us: file_start,
                duration_us: if dur == c.nopts || dur < 0 { 0 } else { dur },
                video,
                audio,
                subtitles,
                chapters,
            },
            tbs,
            selected: (None, None),
            subtitle: None,
        })
    }

    /// Every stream not selected is discarded (the demuxer skips its packets).
    fn discard_others(&mut self) {
        let keep = [self.selected.0, self.selected.1, self.subtitle];
        let all: Vec<usize> = self.tbs.iter().map(|(i, _)| *i).collect();
        for i in all {
            self.input.set_discard(i, !keep.contains(&Some(i)));
        }
    }

    fn tb(&self, index: usize) -> (i32, i32) {
        self.tbs
            .iter()
            .find(|(i, _)| *i == index)
            .map_or((1, 1_000_000), |(_, tb)| *tb)
    }
}

impl Demuxer for HwDemuxer {
    type Packet = ff::Packet;
    type Params = Arc<ff::Params>;

    fn info(&self) -> &MediaInfo {
        &self.info
    }

    fn params(&self, index: usize) -> Option<Arc<ff::Params>> {
        self.input.params(index).map(Arc::new)
    }

    fn select(&mut self, video: Option<usize>, audio: Option<usize>) {
        self.selected = (video, audio);
        self.discard_others();
    }

    fn select_subtitle(&mut self, index: Option<usize>) {
        self.subtitle = index;
        self.discard_others();
    }

    fn read(&mut self) -> Result<Option<(PacketMeta, ff::Packet)>, MediaError> {
        loop {
            let Some(pkt) = self.input.read().map_err(read_err)? else {
                return Ok(None);
            };
            let i = pkt.info();
            let stream = i.stream_index.max(0) as usize;
            if Some(stream) != self.selected.0
                && Some(stream) != self.selected.1
                && Some(stream) != self.subtitle
            {
                continue;
            }
            let tb = self.tb(stream);
            let pts = if i.pts != ff::consts().nopts {
                i.pts
            } else {
                i.dts
            };
            let meta = PacketMeta {
                stream,
                pts_us: to_us(pts, tb),
                duration_us: to_us(i.duration, tb).unwrap_or(0).max(0),
                key: i.flags & ff::consts().pkt_flag_key != 0,
                size: i.size.max(0) as usize,
            };
            return Ok(Some((meta, pkt)));
        }
    }

    fn seek(&mut self, ts_us: i64) -> Result<(), MediaError> {
        self.input.seek(ts_us).map_err(merr)
    }

    /// The attachments that are fonts (already in memory: Matroska reads them with its
    /// header), up to the caps; the others (covers, text) left out.
    fn fonts(&mut self) -> Vec<FontFile> {
        let mut out = Vec::new();
        let mut total = 0usize;
        let mut left_out = 0usize;
        let n = self
            .input
            .streams()
            .iter()
            .map(|s| s.index + 1)
            .max()
            .unwrap_or(0);
        for i in 0..n.max(0) as usize {
            let Some((data, name, mime)) = self.input.attachment(i) else {
                continue;
            };
            if !is_font(&name, &mime, data) {
                continue;
            }
            if out.len() >= MAX_FONTS || total + data.len() > MAX_FONT_BYTES {
                left_out += 1;
                continue;
            }
            total += data.len();
            out.push(FontFile {
                name,
                data: data.into(),
            });
        }
        if left_out > 0 {
            log!(
                "{left_out} font(s) of the file left out: more than {MAX_FONTS} or {} MB",
                MAX_FONT_BYTES >> 20
            );
        }
        out
    }
}

/// A subtitle stream's FFmpeg decoder: pictures composed into one premultiplied picture,
/// mapped for the output; text handed on as ASS events.
pub struct HwSubDecoder {
    dec: ff::SubDecoder,
    name: String,
    tb: (i32, i32),
    said_no_time: bool,
    said_large: bool,
}

/// The canvas a bitmap decoder didn't give (DVB without a display definition segment:
/// ETSI EN 300 743; VobSub without a `size:`): standard definition PAL, or NTSC for a
/// VobSub stream over 480-line video.
fn sd_canvas(codec: &str, video: (u32, u32)) -> (u32, u32) {
    if codec == "dvd_subtitle" && video.1 == 480 {
        (720, 480)
    } else {
        (720, 576)
    }
}

impl SubtitleDecoder for HwSubDecoder {
    type Packet = ff::Packet;

    fn decode(
        &mut self,
        pkt: &ff::Packet,
        meta: &PacketMeta,
        target: &SubtitleTarget,
    ) -> Result<Vec<SubtitleEvent>, MediaError> {
        let Some(info) = self.dec.decode(pkt).map_err(merr)? else {
            return Ok(Vec::new());
        };
        // pts in microseconds (pkt_timebase is set); the packet's when the decoder has none;
        // with no time at all the event is skipped (shown from 0 it would stay up after a
        // seek until the next cue)
        let pts = if info.pts != ff::consts().nopts && i128::from(info.pts).abs() < MAX_TIME_US {
            Some(info.pts)
        } else {
            meta.pts_us.or_else(|| to_us(pkt.info().pts, self.tb))
        };
        let Some(pts) = pts else {
            if !self.said_no_time {
                self.said_no_time = true;
                log!("a {} event without a time: skipped (said once)", self.name);
            }
            return Ok(Vec::new());
        };
        let start = pts.saturating_add(i64::from(info.start_ms) * 1000);
        // PGS: no end (UINT32_MAX), shown until the next display set; none known: the same
        let end = (info.end_ms != u32::MAX && info.end_ms > info.start_ms)
            .then(|| pts.saturating_add(i64::from(info.end_ms) * 1000));
        let canvas = if info.width > 0 && info.height > 0 {
            (info.width as u32, info.height as u32)
        } else {
            sd_canvas(&self.name, target.video_size)
        };
        let rects = self.dec.rects();
        let mut bitmaps = Vec::new();
        let mut out = Vec::new();
        for r in &rects {
            match r {
                ff::SubRect::Bitmap {
                    x,
                    y,
                    w,
                    h,
                    indices,
                    linesize,
                    palette,
                    forced,
                } => bitmaps.push(BitmapRect {
                    x: *x,
                    y: *y,
                    w: *w,
                    h: *h,
                    indices,
                    linesize: *linesize,
                    palette,
                    forced: *forced,
                }),
                ff::SubRect::Ass(text) => out.push(SubtitleEvent::Text(TextEvent {
                    start_us: start,
                    end_us: end,
                    ass: text.clone(),
                })),
            }
        }
        if out.is_empty() {
            let size = picture_size(&bitmaps, canvas, target.forced_only);
            if let Some((w, h)) = size
                && (w > MAX_PICTURE.0 || h > MAX_PICTURE.1)
                && !self.said_large
            {
                self.said_large = true;
                log!(
                    "a {} picture of {w}x{h}, larger than {}x{}: not shown (said once)",
                    self.name,
                    MAX_PICTURE.0,
                    MAX_PICTURE.1
                );
            }
            let source = PaletteSource::for_track(&self.name, canvas, target.video);
            let map = ColourMap::new(source, target.output);
            out.push(SubtitleEvent::Picture {
                start_us: start,
                end_us: end,
                // past MAX_PICTURE: none, the cue clears the screen
                image: compose(&bitmaps, canvas, target.forced_only, &map),
            });
        }
        Ok(out)
    }

    fn flush(&mut self) {
        self.dec.flush();
    }

    fn header(&self) -> String {
        self.dec.header()
    }
}

/// The Pi's video decoder: HEVC through the V4L2 request hwaccel (DRM PRIME frames shown as
/// they are); every other codec, and HEVC the hardware refuses, by FFmpeg on the CPU, each
/// frame copied (or converted) into a scanout buffer ([`SoftOutput`]).
pub struct HwDecoder {
    dec: ff::Decoder,
    tb: (i32, i32),
    threads: u32,
    extra: u32,
    /// Opened with [`TAP_HOLD`] frames more for the video tap.
    tap_room: bool,
    sar: (i32, i32),
    /// The stream's format is a full-range `yuvj` one: its frames are full range whatever
    /// their `color_range` says (FFmpeg sets both for HEVC, hevcdec.c and decode.c).
    full_range: bool,
    /// Opened as a software decoder: its name ("h264", "libdav1d").
    soft_name: Option<String>,
    /// The hardware decoder gave software frames (get_format found no hardware path).
    fell_back: bool,
    /// Its first "out of frame memory" was logged with the CMA left.
    nomem_logged: bool,
    out: SoftOutput,
}

/// A decoded frame on its way to the display: the descriptor's fds stay valid while `frame`
/// holds the decoder's buffer.
struct HwFrame {
    #[allow(dead_code)] // held for its buffer, never read
    frame: ff::Frame,
    desc: PrimeDesc,
    /// Its decoder has frames to spare for the video tap.
    tap_room: bool,
}

impl PrimeFrame for HwFrame {
    fn desc(&self) -> &PrimeDesc {
        &self.desc
    }
    fn holdable(&self) -> Holdable {
        if self.tap_room {
            Holdable::Yes
        } else {
            Holdable::NoRoom
        }
    }
}

/// The colour tags of a frame, for `soft::color`.
fn color_tags(i: &ff::FrameInfo, jpeg: bool) -> ColorTags {
    let c = ff::consts();
    let matrix = if i.colorspace == c.spc_bt2020_ncl || i.colorspace == c.spc_bt2020_cl {
        Matrix::Bt2020
    } else if i.colorspace == c.spc_bt709 {
        Matrix::Bt709
    } else if i.colorspace == c.spc_bt470bg || i.colorspace == c.spc_smpte170m {
        Matrix::Bt601
    } else {
        Matrix::Unspecified
    };
    ColorTags {
        matrix,
        full_range: jpeg || i.color_range == c.range_jpeg,
        hdr: i.color_trc == c.trc_pq || i.color_trc == c.trc_hlg,
    }
}

impl HwDecoder {
    fn sar(&self, i: &ff::FrameInfo) -> (u32, u32) {
        if i.sar_num > 0 && i.sar_den > 0 {
            (i.sar_num as u32, i.sar_den as u32)
        } else if self.sar.0 > 0 && self.sar.1 > 0 {
            (self.sar.0 as u32, self.sar.1 as u32)
        } else {
            (1, 1)
        }
    }

    fn to_decoded(&self, frame: ff::Frame, d: ff::DrmInfo) -> Result<Decoded, MediaError> {
        let c = ff::consts();
        let i = frame.info();
        let n_obj = d.nb_objects.clamp(0, 4) as usize;
        let objects = (0..n_obj)
            .map(|k| PrimeObject {
                fd: d.fd[k],
                size: d.size[k],
                modifier: d.modifier[k],
            })
            .collect();
        let planes = (0..d.nb_planes.clamp(0, 4) as usize)
            .map(|k| PrimePlane {
                object: (d.plane_object[k].max(0) as usize).min(n_obj.saturating_sub(1)),
                offset: d.plane_offset[k].clamp(0, i64::from(u32::MAX)) as u32,
                pitch: d.plane_pitch[k].clamp(0, i64::from(u32::MAX)) as u32,
            })
            .collect();
        let width = i.width.max(0) as u32;
        let height = i.height.max(0) as u32;
        let depth = if d.format == formats::P030 { 10 } else { 8 };
        let (encoding, range) = soft::color(color_tags(&i, self.full_range), width, height, depth);
        let desc = PrimeDesc {
            objects,
            format: d.format,
            planes,
            width,
            height,
            crop_left: i.crop_left.min(u64::from(u32::MAX)) as u32,
            crop_top: i.crop_top.min(u64::from(u32::MAX)) as u32,
            sar: self.sar(&i),
            encoding,
            range,
        };
        let ts = if i.best_effort != c.nopts {
            i.best_effort
        } else {
            i.pts
        };
        Ok(Decoded {
            pts_us: to_us(ts, self.tb),
            corrupt: i.flags & c.frame_flag_corrupt != 0,
            mastering: frame.mastering(),
            light: frame.content_light(),
            interlaced: i.flags & c.frame_flag_interlaced != 0,
            deinterlaced: false,
            frame: Box::new(HwFrame {
                frame,
                desc,
                tap_room: self.tap_room,
            }),
        })
    }

    /// A software frame into a scanout buffer: copied as it is where the plane takes its
    /// format, else converted by libswscale. The decoder's buffer goes back at once.
    fn soft_frame(
        &mut self,
        frame: ff::Frame,
        interlaced: bool,
        deinterlaced: bool,
    ) -> Result<Decoded, MediaError> {
        let c = ff::consts();
        let i = frame.info();
        let pix = frame.pix().ok_or_else(|| {
            MediaError::new(format!(
                "the decoder gave frames of an unknown format ({})",
                i.format
            ))
        })?;
        let kind = pix.kind();
        let (width, height) = (i.width.max(0) as u32, i.height.max(0) as u32);
        let takes = self.out.plane_formats.clone();
        let path = soft::frame_path(kind, |f| takes.contains(&f));
        let key = (i.format, width, height);
        if self.out.logged != Some(key) {
            log!(
                "software frames: {} {width}x{height}, {path}",
                ff::pix_fmt_name(i.format)
            );
            self.out.logged = Some(key);
        }
        let (fourcc, target) = match path {
            FramePath::Copy { fourcc } => {
                self.out.conversion = Some(Conversion::Copied);
                (fourcc, None)
            }
            FramePath::Convert { target, fourcc } => {
                self.out.conversion = Some(Conversion::Converted);
                (fourcc, Some(target))
            }
            FramePath::Unsupported => {
                return Err(MediaError::new(format!(
                    "the video plane takes no format for {} frames",
                    ff::pix_fmt_name(i.format)
                )));
            }
        };
        let layout = formats::layout(fourcc, width, height).ok_or_else(|| {
            MediaError::new(format!("no buffer layout for {width}x{height} frames"))
        })?;
        let t0 = Instant::now();
        let mut w = self
            .out
            .pool_for(layout)?
            .take(Duration::from_secs(2))
            .map_err(|e| MediaError::new(format!("no scanout buffer: {e}")))?
            .ok_or_else(|| MediaError::new("no scanout buffer came back within 2 s"))?;
        match target {
            None => {
                let planes = frame
                    .planes()
                    .ok_or_else(|| MediaError::new("the frame's planes can't be read"))?;
                soft::copy_frame(&planes, &layout, w.bytes()).map_err(MediaError::new)?;
            }
            Some(t) => {
                if !self.out.scaler.as_ref().is_some_and(|s| s.fits(&i)) {
                    self.out.scaler = None;
                    self.out.scaler =
                        Some(ff::Scaler::new(i.format, width, height, t).map_err(merr)?);
                }
                if let Some(s) = self.out.scaler.as_mut() {
                    s.convert(&frame, &layout, w.bytes()).map_err(merr)?;
                }
            }
        }
        let tags = color_tags(&i, pix.jpeg != 0);
        let (encoding, range) = match target {
            None => soft::color(tags, width, height, kind.depth()),
            Some(_) => soft::converted_color(kind, pix.jpeg != 0, tags, width, height),
        };
        let shown = w
            .finish(FrameMeta {
                sar: self.sar(&i),
                encoding,
                range,
            })
            .map_err(|e| MediaError::new(format!("finishing a scanout buffer: {e}")))?;
        self.out.copy.add(t0.elapsed().as_micros() as u64);
        let ts = if deinterlaced {
            to_us(i.pts, self.out.deint_tb)
        } else if i.best_effort != c.nopts {
            to_us(i.best_effort, self.tb)
        } else {
            to_us(i.pts, self.tb)
        };
        Ok(Decoded {
            pts_us: ts,
            corrupt: i.flags & c.frame_flag_corrupt != 0,
            mastering: frame.mastering(),
            light: frame.content_light(),
            interlaced,
            deinterlaced,
            frame: Box::new(shown),
        })
    }

    /// An interlaced frame (or any frame once the graph runs) into `bwdif`; what it gives
    /// waits in `pending`. `Err` when the graph can't be made or fed: the caller shows the
    /// frame woven, and deinterlacing stays off for the decoder.
    fn deinterlace(&mut self, frame: &mut ff::Frame) -> Result<(), String> {
        let i = frame.info();
        if !self.out.deint.as_ref().is_some_and(|d| d.fits(&i)) {
            self.out.deint = None;
            let d = ff::Deinterlacer::new(frame, self.tb, self.out.rate, self.out.threads)
                .map_err(|e| e.to_string())?;
            log!(
                "bwdif for {} {}x{} frames (send field, interlaced frames only), output time base {}/{}",
                ff::pix_fmt_name(i.format),
                i.width,
                i.height,
                d.out_tb.0,
                d.out_tb.1
            );
            self.out.deint_tb = d.out_tb;
            self.out.deint = Some(d);
        }
        let Some(d) = self.out.deint.as_mut() else {
            return Err("no graph".into());
        };
        d.push(Some(frame)).map_err(|e| e.to_string())?;
        while let Some(f) = d.pull().map_err(|e| e.to_string())? {
            self.out.pending.push_back((f, true, true));
        }
        Ok(())
    }

    fn soft_decoding(&self) -> Decoding {
        let threads = self.dec.threading();
        Decoding::Software(SoftwareDecoding {
            decoder: self.soft_name.as_deref().unwrap_or("hevc").to_string(),
            threads: threads.count,
            threading: threads.kind,
            conversion: self.out.conversion,
            deinterlacing: self.out.deint.is_some(),
        })
    }

    fn soft_label(&self) -> String {
        format!(
            "software {}, {}{}",
            self.soft_name.as_deref().unwrap_or("hevc"),
            self.dec.threading(),
            if self.out.deint.is_some() {
                ", bwdif"
            } else {
                ""
            }
        )
    }
}

/// Where a software decoder's frames go: scanout buffers from a DMA heap the display
/// imports, libswscale for formats the plane doesn't take, and `bwdif` for interlaced
/// frames.
struct SoftOutput {
    display: Arc<Display>,
    plane_formats: Arc<Vec<u32>>,
    /// The heaps to try, in order; the one that worked.
    heaps: Vec<String>,
    heap: Option<Arc<DmaHeap>>,
    /// The frame queue plus the frames the display holds (on screen, pending), the one in
    /// the presenter's hand and the one being written.
    capacity: usize,
    pool: Option<Pool>,
    scaler: Option<ff::Scaler>,
    /// The frames' format and size last logged.
    logged: Option<(i32, u32, u32)>,
    /// How the last frame reached the plane.
    conversion: Option<Conversion>,
    deinterlace: bool,
    deint: Option<ff::Deinterlacer>,
    deint_tb: (i32, i32),
    /// The graph was given the end of the stream.
    deint_drained: bool,
    /// Frames waiting to be shown, in order: (frame, interlaced, deinterlaced).
    pending: VecDeque<(ff::Frame, bool, bool)>,
    rate: (u32, u32),
    threads: u32,
    /// Time to take a buffer and copy (or convert) a frame into it.
    copy: DecodeTimes,
}

impl SoftOutput {
    fn new(b: &HwBackend, s: &Settings, rate: (u32, u32)) -> SoftOutput {
        let mut heaps = vec![s.dma_heap.clone()];
        for h in ["system", "linux,cma", "reserved"] {
            if !heaps.iter().any(|x| x == h) {
                heaps.push(h.into());
            }
        }
        SoftOutput {
            display: b.display.clone(),
            plane_formats: b.plane_formats.clone(),
            heaps,
            heap: None,
            capacity: s.frame_queue + 4,
            pool: None,
            scaler: None,
            logged: None,
            conversion: None,
            deinterlace: s.deinterlace && ff::has_bwdif(),
            deint: None,
            deint_tb: (1, 1_000_000),
            deint_drained: false,
            pending: VecDeque::new(),
            rate,
            threads: s.soft_threads,
            copy: DecodeTimes::default(),
        }
    }

    /// The pool for frames of `layout`: the one there, or a new one (the old one's buffers
    /// go once the display lets go of them).
    fn pool_for(&mut self, layout: Layout) -> Result<&Pool, MediaError> {
        if !self.pool.as_ref().is_some_and(|p| *p.layout() == layout) {
            if self.pool.take().is_some() {
                // the old buffers' framebuffers go, so their memory can (frames of theirs
                // still queued are imported again when shown)
                self.display.forget_buffers();
            }
            self.pool = Some(self.new_pool(layout)?);
        }
        self.pool
            .as_ref()
            .ok_or_else(|| MediaError::new("no scanout pool"))
    }

    fn new_pool(&mut self, layout: Layout) -> Result<Pool, MediaError> {
        let heap = match &self.heap {
            Some(h) => h.clone(),
            None => self.pick_heap(&layout)?,
        };
        log!(
            "scanout pool: up to {} buffers of {} {}x{} ({:.1} MB each) from {}",
            self.capacity,
            formats::fourcc_name(layout.format.fourcc),
            layout.width,
            layout.height,
            layout.size as f64 / 1e6,
            heap.name()
        );
        Ok(Pool::new(heap, layout, self.capacity))
    }

    /// The first heap that gives a buffer the display imports.
    fn pick_heap(&mut self, layout: &Layout) -> Result<Arc<DmaHeap>, MediaError> {
        let mut why = Vec::new();
        for name in &self.heaps {
            let heap = match DmaHeap::open(name) {
                Ok(h) => Arc::new(h),
                Err(e) => {
                    why.push(format!("{name}: {e}"));
                    continue;
                }
            };
            let pool = Pool::new(heap.clone(), *layout, 1);
            let frame = match pool.take(Duration::ZERO) {
                Ok(Some(w)) => w.finish(FrameMeta {
                    sar: (1, 1),
                    encoding: Default::default(),
                    range: Default::default(),
                }),
                Ok(None) => Err(std::io::Error::other("no buffer")),
                Err(e) => Err(e),
            };
            match frame.map_err(|e| e.to_string()).and_then(|f| {
                self.display
                    .check_import(f.desc())
                    .map_err(|e| format!("the display refuses its buffers: {e}"))
            }) {
                Ok(()) => {
                    log!("software frames go into {}", heap.name());
                    self.heap = Some(heap.clone());
                    return Ok(heap);
                }
                Err(e) => why.push(format!("{name}: {e}")),
            }
        }
        Err(MediaError::new(format!(
            "no DMA heap for software frames ({})",
            why.join("; ")
        )))
    }
}

impl HwDecoder {
    /// Logs the decoder's first "out of frame memory" (`ENOMEM`: the V4L2 decoder found no
    /// CMA for a frame) with the CMA left; the decode thread holds pictures back and reopens.
    fn on_error<T>(&mut self, r: Result<T, MediaError>) -> Result<T, MediaError> {
        if let Err(e) = &r
            && e.errno == Some(libc::ENOMEM)
            && !self.nomem_logged
        {
            self.nomem_logged = true;
            log!(
                "the HEVC decoder is out of frame memory{}",
                crate::cma::kib()
                    .map(|(free, total)| format!(
                        ": {} of {} MiB of CMA free",
                        free / 1024,
                        total / 1024
                    ))
                    .unwrap_or_default()
            );
        }
        r
    }
}

impl VideoDecoder for HwDecoder {
    type Packet = ff::Packet;

    fn send(&mut self, pkt: Option<&ff::Packet>) -> Result<bool, MediaError> {
        let r = self.dec.send(pkt).map_err(dec_err);
        self.on_error(r)
    }

    fn receive(&mut self) -> Result<Received, MediaError> {
        loop {
            if let Some((f, interlaced, deinterlaced)) = self.out.pending.pop_front() {
                return self
                    .soft_frame(f, interlaced, deinterlaced)
                    .map(Received::Frame);
            }
            let received = self.dec.receive().map_err(dec_err);
            let mut f = match self.on_error(received)? {
                ff::Received::Again => return Ok(Received::Again),
                ff::Received::Eof => {
                    // the deinterlacer's last frames, once
                    if !self.out.deint_drained
                        && let Some(d) = self.out.deint.as_mut()
                    {
                        self.out.deint_drained = true;
                        let _ = d.push(None);
                        while let Ok(Some(f)) = d.pull() {
                            self.out.pending.push_back((f, true, true));
                        }
                        continue;
                    }
                    return Ok(Received::Eof);
                }
                ff::Received::Frame(f) => f,
            };
            if let Some(d) = f.drm() {
                return self.to_decoded(f, d).map(Received::Frame);
            }
            if f.info().format == ff::consts().pix_drm_prime {
                // a hardware frame without its buffer (the V4L2 decoder found no memory for
                // one, CMA being full): a damaged frame, skipped; not a reason to decode in
                // software, which can't read a DRM PRIME frame anyway
                return self.on_error(Err(MediaError::of(
                    FailureKind::Decoder,
                    Some(libc::ENOMEM),
                    "the hardware decoder gave a frame without a buffer (no memory for it)",
                )));
            }
            if self.soft_name.is_none() && !self.fell_back {
                self.fell_back = true;
                log!(
                    "the hardware decoder gave a {} frame: HEVC decodes in software from here",
                    ff::pix_fmt_name(f.info().format)
                );
            }
            let interlaced = f.info().flags & ff::consts().frame_flag_interlaced != 0;
            if self.out.deinterlace && (interlaced || self.out.deint.is_some()) {
                match self.deinterlace(&mut f) {
                    Ok(()) => continue,
                    Err(e) => {
                        log!("can't deinterlace ({e}): interlaced frames are shown woven");
                        self.out.deinterlace = false;
                        self.out.deint = None;
                        // after the graph's frames still waiting, not before them
                        if !self.out.pending.is_empty() {
                            self.out.pending.push_back((f, interlaced, false));
                            continue;
                        }
                    }
                }
            }
            return self.soft_frame(f, interlaced, false).map(Received::Frame);
        }
    }

    fn flush(&mut self) {
        self.dec.flush();
        // the graph holds frames of before the seek: a new one at the next interlaced frame
        self.out.deint = None;
        self.out.deint_drained = false;
        self.out.pending.clear();
    }

    fn describe(&self) -> String {
        match &self.soft_name {
            Some(name) => format!(
                "{name} on the CPU ({} of {} asked for), frames copied into scanout buffers{}",
                self.dec.threading(),
                self.threads,
                if self.out.deinterlace {
                    ", bwdif for interlaced frames"
                } else {
                    ""
                }
            ),
            None => {
                let (fmt, sw) = self.dec.formats();
                format!(
                    "hevc, output {fmt} (sw {sw}; set at the first get_format), {} threads, extra_hw_frames {}",
                    self.threads, self.extra
                )
            }
        }
    }

    fn software(&self) -> bool {
        self.soft_name.is_some() || self.fell_back
    }

    fn label(&self) -> String {
        if self.software() {
            self.soft_label()
        } else {
            "hardware".into()
        }
    }

    fn decoding(&self) -> Decoding {
        if self.software() {
            self.soft_decoding()
        } else {
            Decoding::Hardware
        }
    }

    fn catch_up(&mut self, level: CatchUp) {
        if self.software() {
            self.dec.catch_up(level as i32);
        }
    }

    fn stats(&self) -> String {
        let Some(pool) = &self.out.pool else {
            return String::new();
        };
        let (made, _) = pool.counts();
        let l = pool.layout();
        format!(
            "copy into scanout buffers {:.1} ms a frame on average, worst {:.1} ms; {made} of {} buffers made ({} {}x{}, {:.1} MB each, {})",
            self.out.copy.average_us() as f64 / 1000.0,
            self.out.copy.worst_us as f64 / 1000.0,
            pool.capacity(),
            formats::fourcc_name(l.format.fourcc),
            l.width,
            l.height,
            l.size as f64 / 1e6,
            pool.allocator()
        )
    }
}

/// What turns packets into the PCM's bytes.
enum Packer {
    /// IEC 61937 bursts from FFmpeg's `spdif` muxer.
    Spdif {
        spdif: ff::Spdif,
        wire: WireFormat,
        burst_logged: bool,
    },
    /// FFmpeg's decoder, then libswresample to S32 in the PCM's channel order.
    Pcm(Box<PcmDecoder>),
}

struct PcmDecoder {
    dec: ff::Decoder,
    plan: PcmPlan,
    /// The PCM's slots as read back (else planned): the matrix's rows.
    order: Vec<Option<Speaker>>,
    tb: (i32, i32),
    /// The resampler for the frames coming now (it knows their kind).
    swr: Option<ff::Resampler>,
    /// A kind of frame no resampler could be made for, and how many of its frames were
    /// dropped since: logged at the first, the 10th, 100th, ...
    refused: Option<(FrameKind, u64)>,
    priming: Priming,
    /// Kept alive with [`PcmIdle::Noise`]: the noise the silence it makes up is made of (idle
    /// fill, a lead-in, a gap, the decoder's priming), never added to decoded audio.
    noise: Option<IdleNoise>,
}

/// Rounds of send and receive one packet may take before the decoder counts as stuck.
const MAX_SEND_ROUNDS: u32 = 8;

impl PcmDecoder {
    fn frame_bytes(&self) -> usize {
        usize::from(self.plan.channels) * 4
    }

    /// Decodes one packet, appending what it gives (S32 frames) to `out`.
    fn decode(&mut self, pkt: &ff::Packet, out: &mut Vec<u8>) -> Result<(), MediaError> {
        let i = pkt.info();
        let ts = if i.pts != ff::consts().nopts {
            i.pts
        } else {
            i.dts
        };
        self.priming.packet(to_us(ts, self.tb));
        let r = self.send(pkt, out);
        self.priming.packet_done(r.is_ok());
        r
    }

    fn send(&mut self, pkt: &ff::Packet, out: &mut Vec<u8>) -> Result<(), MediaError> {
        for _ in 0..MAX_SEND_ROUNDS {
            let taken = self.dec.send(Some(pkt)).map_err(merr)?;
            self.drain(out)?;
            if taken {
                return Ok(());
            }
        }
        Err(MediaError::new(
            "the audio decoder takes no packet though it gives no frame",
        ))
    }

    fn drain(&mut self, out: &mut Vec<u8>) -> Result<(), MediaError> {
        loop {
            match self.dec.receive().map_err(merr)? {
                ff::Received::Frame(f) => self.frame(&f, out)?,
                ff::Received::Again | ff::Received::Eof => return Ok(()),
            }
        }
    }

    /// A resampler for frames of `kind` (`f` is one); `false` when none can be made (logged
    /// once a kind, its frames then dropped).
    fn resampler_for(&mut self, f: &ff::Frame, kind: &FrameKind) -> bool {
        if let Some((k, n)) = self.refused.as_mut()
            && k == kind
        {
            *n += 1;
            if [10, 100, 1_000, 10_000, 100_000].contains(n) {
                log!("decoded audio: {n} frames of {kind} dropped so far");
            }
            return false;
        }
        if self.swr.as_ref().is_some_and(|r| r.kind() == kind) {
            return true;
        }
        self.swr = None;
        let m = pcm::matrix(&kind.layout, &self.order);
        let made = match kind.refusal() {
            Some(why) => Err(why),
            None => ff::Resampler::new(f, self.plan.rate, self.plan.channels, &m.gains)
                .map_err(|e| e.to_string()),
        };
        match made {
            Ok(r) => {
                let resampled = if kind.rate as u32 == self.plan.rate {
                    String::new()
                } else {
                    format!(", resampled from {} Hz", kind.rate)
                };
                log!(
                    "decoded audio: {} {} Hz {} to {} Hz x {} ({}): {}{resampled}",
                    ff::sample_fmt_name(kind.format),
                    kind.rate,
                    pcm::source_name(&kind.layout),
                    self.plan.rate,
                    self.plan.channels,
                    PcmPlan::order_names(&self.order),
                    m.describe(&kind.layout)
                );
                self.swr = Some(r);
                self.refused = None;
                true
            }
            Err(why) => {
                log!("decoded audio: no resampler for {kind}: {why}; its frames are dropped");
                self.refused = Some((kind.clone(), 1));
                false
            }
        }
    }

    fn frame(&mut self, f: &ff::Frame, out: &mut Vec<u8>) -> Result<(), MediaError> {
        let a = f.audio();
        if a.nb_samples <= 0 {
            return Ok(());
        }
        let kind = f.audio_kind();
        if !self.resampler_for(f, &kind) {
            return Ok(());
        }
        let ts = if a.best_effort != ff::consts().nopts {
            a.best_effort
        } else {
            a.pts
        };
        let silence = self.priming.frame(to_us(ts, self.tb), self.plan.rate);
        if silence > 0 {
            let bytes = silence as usize * self.frame_bytes();
            match self.noise.as_mut() {
                Some(n) => n.extend(out, bytes),
                None => out.resize(out.len() + bytes, 0),
            }
            log!(
                "the decoder's first samples come after its first packet: {silence} frames of silence first"
            );
        }
        if let Some(r) = self.swr.as_mut() {
            r.convert(f, out).map_err(merr)?;
        }
        Ok(())
    }

    fn reset(&mut self) {
        self.dec.flush();
        self.swr = None;
        self.refused = None;
        self.priming.reset();
    }
}

pub struct HwSink {
    pcm: alsa::Pcm,
    packer: Packer,
    params: Arc<ff::Params>,
    rate: u32,
    channels: u8,
    downmix: Option<Downmix>,
    /// The output, for the log.
    what: String,
    frame_bytes: usize,
    /// Packed and written units (`outbox`): what waits, and what a rewind may take back.
    out: Outbox,
    /// What a kept-alive PCM carries while the stream has nothing to play, on a wire (decoded
    /// audio: zeros, or the decoder's noise).
    idle: IdleFill,
    /// The next silence packed is a lead-in (nothing packed since the packer started).
    lead_in: bool,
    /// One packet's output before it becomes a unit.
    scratch: Vec<u8>,
    last_err: Option<alsa::AlsaError>,
    hw_pause: bool,
}

impl HwSink {
    fn frame_bytes(&self) -> usize {
        self.frame_bytes
    }

    /// What a rewind leaves of the PCM's unplayed frames: `REWIND_MARGIN_US`, or a period
    /// when the hardware's position moves in periods (a batch device).
    fn rewind_margin(&self) -> u64 {
        let c = &self.pcm.config;
        if c.batch {
            c.period_frames
        } else {
            u64::from(self.rate) * REWIND_MARGIN_US / 1_000_000
        }
    }

    /// Frames between the idle fill's boundaries.
    fn idle_step(&self) -> usize {
        match &self.packer {
            Packer::Spdif { wire, .. } => wire.idle_unit(self.idle),
            Packer::Pcm(_) => 1,
        }
    }

    /// What writes, silence and rewinds come in multiples of ([`WireFormat::rewind_align`]:
    /// 64 frames on HBR, else 1).
    fn align(&self) -> u64 {
        match &self.packer {
            Packer::Spdif { wire, .. } => wire.rewind_align(),
            Packer::Pcm(_) => 1,
        }
    }
}

/// What a rewind leaves of the PCM's unplayed frames: what the hardware may already have
/// fetched past the position alsa-lib reports. Unverified on the Pi: if the HDMI DMA's position
/// (`hw_ptr` in the PCM's `status` under `/proc/asound`) moves only in whole periods, 4 ms is
/// too little and a period is needed, as for a device alsa reports as batch.
const REWIND_MARGIN_US: u64 = 4_000;

fn sink_err(e: alsa::AlsaError) -> SinkError {
    if e.code == -libc::EPIPE || e.code == -libc::ESTRPIPE {
        SinkError::Underrun
    } else {
        SinkError::Fatal(e.to_string())
    }
}

impl AudioSink for HwSink {
    type Packet = ff::Packet;

    fn rate(&self) -> u32 {
        self.rate
    }

    fn channels(&self) -> u8 {
        self.channels
    }

    fn downmix(&self) -> Option<Downmix> {
        self.downmix
    }

    fn pack(&mut self, mut pkt: ff::Packet, silence: u64) -> Result<u64, MediaError> {
        let fb = self.frame_bytes();
        // whole runs of `align` frames, so the write position stays on such a boundary; whole
        // empty MAT bursts where they are the idle fill
        let align = self.align();
        let mat = match &self.packer {
            Packer::Spdif { wire, .. } if self.idle == IdleFill::EmptyMat => {
                wire.idle_unit(self.idle) as u64
            }
            _ => 0,
        };
        let silence = outbox::silence_frames(silence, align, mat, self.lead_in);
        let HwSink {
            packer,
            scratch,
            out,
            idle,
            ..
        } = self;
        scratch.clear();
        match packer {
            Packer::Spdif { spdif, .. } => {
                spdif.write(&mut pkt).map_err(merr)?;
                spdif.take_output(scratch);
            }
            Packer::Pcm(d) => d.decode(&pkt, scratch)?,
        }
        let mut queued = 0;
        if silence > 0 {
            // before what this packet produced: what it completed plays after the silence
            let frames = (silence as usize).min((16 << 20) / fb);
            let mut bytes = Vec::new();
            let step = match packer {
                Packer::Spdif { wire, .. } if mat > 0 => {
                    iec61937::idle_fill(wire, *idle, frames, &mut bytes);
                    mat as usize
                }
                Packer::Pcm(d) if d.noise.is_some() => {
                    if let Some(n) = d.noise.as_mut() {
                        n.extend(&mut bytes, frames * fb);
                    }
                    1
                }
                _ => {
                    bytes.resize(frames * fb, 0);
                    align as usize
                }
            };
            queued = (bytes.len() / fb) as u64;
            out.push(bytes, true, step);
        }
        // a burst is cut only at its start; LPCM anywhere
        let step = match packer {
            Packer::Spdif { wire, .. } => wire.burst_bytes().map_or(0, |b| b / fb),
            Packer::Pcm(_) => 1,
        };
        if let Packer::Spdif {
            wire, burst_logged, ..
        } = packer
            && !*burst_logged
            && scratch.len() >= iec61937::BURST_HEADER_BYTES
        {
            *burst_logged = true;
            let n = wire
                .burst_bytes()
                .unwrap_or(scratch.len())
                .min(scratch.len());
            match iec61937::check_burst(wire, &scratch[..n]) {
                Ok(h) => log!("first IEC 61937 burst: {h:?}, {} bytes out", scratch.len()),
                Err(e) => log!(
                    "the first burst doesn't look like {}: {e:?}",
                    wire.codec.name()
                ),
            }
        }
        out.push(std::mem::take(scratch), true, step);
        self.lead_in = false;
        Ok(queued)
    }

    fn pending_bytes(&self) -> usize {
        self.out.pending_frames() as usize * self.frame_bytes()
    }

    fn write(&mut self) -> Result<usize, SinkError> {
        let align = self.align();
        // at most `outbox::WRITE_MAX_US` at once (the plugin converts all of a write before
        // the hardware sees any of it), but a burst whole
        let cap = outbox::write_cap(self.rate, align);
        let frames = match &self.packer {
            Packer::Spdif { .. } => {
                // as much as the PCM takes, ending on a unit's boundary: a burst never split
                // between two writes (an underrun can lose one and play the other), in whole
                // runs of `align` frames (the write position stays where a rewind of whole
                // runs lands on a unit's start)
                let avail = self.pcm.avail().map_err(|e| {
                    let r = sink_err(e.clone());
                    self.last_err = Some(e);
                    r
                })?;
                self.out.write_frames(cap, avail, align)
            }
            // LPCM, cut anywhere: what the PCM doesn't take now waits
            Packer::Pcm(_) => ((self.out.front_bytes().len() / self.frame_bytes) as u64).min(cap),
        };
        let bytes = frames as usize * self.frame_bytes;
        match self.pcm.write(&self.out.front_bytes()[..bytes]) {
            Ok(n) => {
                self.out.written(n as u64);
                Ok(n)
            }
            Err(e) => {
                let r = sink_err(e.clone());
                self.last_err = Some(e);
                Err(r)
            }
        }
    }

    fn start(&mut self) -> Result<(), SinkError> {
        self.pcm.start().map_err(|e| {
            let r = sink_err(e.clone());
            self.last_err = Some(e);
            r
        })
    }

    fn status(&mut self) -> Result<SinkStatus, SinkError> {
        let s = self.pcm.status().map_err(sink_err)?;
        if s.state == PcmState::Disconnected {
            return Err(SinkError::Fatal(
                "the HDMI audio device is gone (TV off or unplugged?)".into(),
            ));
        }
        if s.state == PcmState::Suspended {
            self.last_err = Some(alsa::AlsaError {
                what: "suspended",
                code: -libc::ESTRPIPE,
            });
        }
        Ok(SinkStatus {
            running: s.state == PcmState::Running,
            xrun: matches!(s.state, PcmState::Xrun | PcmState::Suspended),
            delay_frames: s.delay_frames,
            avail_frames: s.avail_frames,
            tstamp_us: s.tstamp_us,
        })
    }

    fn pause(&mut self, on: bool) -> Result<bool, MediaError> {
        if !self.hw_pause || !self.pcm.config.can_pause {
            return Ok(false);
        }
        self.pcm.pause(on).map_err(merr)?;
        Ok(true)
    }

    fn reset(&mut self) -> Result<(), MediaError> {
        self.pcm.drop_and_prepare().map_err(merr)?;
        match &mut self.packer {
            Packer::Spdif { spdif, wire, .. } => {
                *spdif = ff::Spdif::new(&self.params, wire.dtshd_rate).map_err(merr)?;
            }
            Packer::Pcm(d) => d.reset(),
        }
        self.out = Outbox::new(
            self.frame_bytes,
            self.pcm.config.buffer_frames.saturating_mul(2),
        );
        self.last_err = None;
        self.lead_in = true;
        Ok(())
    }

    fn recover(&mut self) -> Result<(), MediaError> {
        self.out.forget_written();
        match self.last_err.take() {
            Some(e) => self.pcm.recover(&e).map_err(merr),
            None => self.pcm.drop_and_prepare().map_err(merr),
        }
    }

    fn wait(&mut self, timeout: Duration) {
        self.pcm.wait(timeout);
    }

    fn period_frames(&self) -> u64 {
        self.pcm.config.period_frames
    }

    fn buffer_frames(&self) -> u64 {
        self.pcm.config.buffer_frames
    }

    fn can_keep_alive(&self) -> bool {
        true
    }

    fn idle_name(&self) -> &'static str {
        match &self.packer {
            Packer::Pcm(d) if d.noise.is_some() => PcmIdle::Noise.name(),
            _ => self.idle.name(),
        }
    }

    fn idle(&mut self, frames: u64) -> u64 {
        let (mut bytes, step) = (Vec::new(), self.idle_step());
        let n = match &mut self.packer {
            Packer::Spdif { wire, .. } => {
                iec61937::idle_fill(wire, self.idle, frames as usize, &mut bytes)
            }
            Packer::Pcm(d) => {
                let len = frames as usize * self.frame_bytes;
                match d.noise.as_mut() {
                    Some(n) => n.extend(&mut bytes, len),
                    None => bytes.resize(len, 0),
                }
                frames as usize
            }
        };
        self.out.push_idle_front(bytes, step);
        n as u64
    }

    fn idle_unit(&self) -> u64 {
        self.idle_step() as u64
    }

    fn idle_first(&self) -> bool {
        self.out.idle_first()
    }

    fn front_started(&self) -> bool {
        self.out.front_started()
    }

    fn real_pending_frames(&self) -> u64 {
        self.out.real_pending_frames()
    }

    fn rewind(&mut self, replay: bool, keep: u64) -> Result<(u64, u64), SinkError> {
        let margin = self.rewind_margin().max(keep);
        let can = self.pcm.rewindable().map_err(sink_err)?;
        // whole runs of `align` (64 frames on HBR: `WireFormat::rewind_align` says why); the
        // rest stays to play, a unit cut by it going out whole
        let align = self.align();
        let n = self.out.rewind_to(can.saturating_sub(margin)) / align * align;
        let done = self.pcm.rewind(n).map_err(sink_err)?;
        if done % align != 0 {
            log!(
                "the PCM took back {done} of {n} frames: alsa-lib's channel-status block moves by {} frames",
                3 * done % 192
            );
        }
        // alsa-lib took what it said it could; anything less cuts a unit, whose rest is
        // written again after the idle (a receiver skips data without a preamble)
        let real = self.out.take_back(done, replay);
        self.out.drop_pending_idle();
        Ok((done, real))
    }

    fn stop_idle(&mut self) -> Result<(), MediaError> {
        self.pcm.drop_and_prepare().map_err(merr)?;
        self.out.drop_idle();
        self.last_err = None;
        Ok(())
    }

    fn restart_packer(&mut self) -> Result<(), MediaError> {
        match &mut self.packer {
            Packer::Spdif { spdif, wire, .. } => {
                *spdif = ff::Spdif::new(&self.params, wire.dtshd_rate).map_err(merr)?;
            }
            Packer::Pcm(d) => d.reset(),
        }
        self.out.clear_pending();
        self.lead_in = true;
        Ok(())
    }

    fn describe(&self) -> String {
        let c = &self.pcm.config;
        let rate = u64::from(c.rate.max(1));
        format!(
            "{} {} {} Hz {} ch ({}), buffer {} frames ({} ms), period {} frames ({} ms), boundary {}, hardware pause {}, rewind margin {} ms (position {})",
            c.device,
            c.format.name(),
            c.rate,
            c.channels,
            self.what,
            c.buffer_frames,
            c.buffer_frames * 1000 / rate,
            c.period_frames,
            c.period_frames * 1000 / rate,
            c.boundary,
            if c.can_pause {
                "available"
            } else {
                "not available"
            },
            self.rewind_margin() * 1000 / rate,
            if c.batch {
                "by periods: batch"
            } else {
                "by frames"
            }
        )
    }
}

fn list_dir(path: &str) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(path)
        .map(|d| {
            d.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// What `--probe` reports for playback: FFmpeg's hardware path, the decoder devices, the
/// DMA heaps, the ALSA cards, the HDMI sink's ELD, and which passthrough formats the HDMI
/// PCM accepts (each opened and closed again, nothing played).
pub fn probe_report(settings: &Settings) -> String {
    let mut s = String::new();
    match ff::init(&settings.ffmpeg_log) {
        Ok(_) => {
            let _ = writeln!(
                s,
                "media: FFmpeg HEVC DRM PRIME hwaccel: {}",
                match ff::hevc_drm_hwaccel() {
                    1 => "yes",
                    0 => "no",
                    _ => "no HEVC decoder",
                }
            );
            let _ = writeln!(s, "media: software decoders: {}", soft_decoders());
            let _ = writeln!(
                s,
                "media: bwdif deinterlacer: {}; libswscale: {}",
                if ff::has_bwdif() { "yes" } else { "no" },
                ff::swscale_release()
            );
        }
        Err(e) => {
            let _ = writeln!(s, "media: FFmpeg shim check failed: {e}");
        }
    }
    for v in list_dir("/sys/class/video4linux") {
        let name =
            std::fs::read_to_string(format!("/sys/class/video4linux/{v}/name")).unwrap_or_default();
        let _ = writeln!(s, "media: /dev/{v}: {}", name.trim());
    }
    let media: Vec<String> = list_dir("/dev")
        .into_iter()
        .filter(|d| d.starts_with("media"))
        .collect();
    let _ = writeln!(
        s,
        "media: media devices: {}",
        if media.is_empty() {
            "none".into()
        } else {
            media.join(", ")
        }
    );
    let heaps = list_dir("/dev/dma_heap");
    let _ = writeln!(
        s,
        "media: DMA heaps: {}",
        if heaps.is_empty() {
            "none".into()
        } else {
            heaps.join(", ")
        }
    );
    let cards = std::fs::read_to_string("/proc/asound/cards").unwrap_or_else(|e| format!("({e})"));
    for l in cards.lines() {
        let _ = writeln!(s, "media: alsa {l}");
    }
    match alsa::read_eld(&settings.alsa_card) {
        Ok(bytes) => {
            let hex: Vec<String> = bytes.iter().take(64).map(|b| format!("{b:02x}")).collect();
            let _ = writeln!(
                s,
                "media: ELD of {} ({} bytes): {}",
                settings.alsa_card,
                bytes.len(),
                hex.join(" ")
            );
            match Eld::parse(&bytes) {
                Ok(e) => {
                    let _ = writeln!(
                        s,
                        "media: ELD sink {:?}, Atmos {}",
                        e.monitor_name,
                        e.atmos()
                    );
                    for sad in &e.sads {
                        let _ = writeln!(s, "media:   {sad}");
                    }
                }
                Err(e) => {
                    let _ = writeln!(
                        s,
                        "media: ELD doesn't parse: {e:?} (no sink, or the TV is off)"
                    );
                }
            }
        }
        Err(e) => {
            let _ = writeln!(s, "media: no ELD on {}: {e}", settings.alsa_card);
        }
    }
    for (codec, rate) in [
        (Codec::Ac3, 48000),
        (Codec::Eac3, 48000),
        (Codec::TrueHd, 48000),
        (Codec::DtsHd { hd_ma: true }, 48000),
    ] {
        let Some(w) = iec61937::wire_format(codec, rate) else {
            continue;
        };
        let dev = w.alsa_device(&settings.alsa_device);
        match alsa::Pcm::open(
            &dev,
            w.rate,
            u32::from(w.channels),
            alsa::Format::S16,
            settings.audio_buffer,
            settings.audio_periods,
        ) {
            Ok(p) => {
                let c = &p.config;
                let _ = writeln!(
                    s,
                    "media: PCM for {w}: accepted, buffer {} period {} frames, pause {}",
                    c.buffer_frames, c.period_frames, c.can_pause
                );
            }
            Err(e) => {
                let _ = writeln!(s, "media: PCM for {w} ({dev}): refused: {e}");
            }
        }
    }
    // LPCM as decoded audio opens it: the kernel picks the channel allocation from the ELD
    // (or refuses), and reports its channel map
    for channels in [2u8, 6, 8] {
        let dev = format!(
            "{},AES0=0x04,AES1=0x82,AES2=0x00,AES3=0x02",
            settings.alsa_device
        );
        match alsa::Pcm::open(
            &dev,
            48000,
            u32::from(channels),
            alsa::Format::S32,
            settings.audio_buffer,
            settings.audio_periods,
        ) {
            Ok(mut p) => {
                let map = p.chmap();
                let _ = writeln!(
                    s,
                    "media: PCM for LPCM 48000 Hz x {channels} ch S32_LE: accepted, channel map {}",
                    map.map_or("not reported".into(), |m| PcmPlan::order_names(
                        &pcm::order_from_alsa(&m)
                    ))
                );
            }
            Err(e) => {
                let _ = writeln!(
                    s,
                    "media: PCM for LPCM 48000 Hz x {channels} ch ({dev}): refused: {e}"
                );
            }
        }
    }
    s
}
