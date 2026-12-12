// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The Pi's backend: FFmpeg's demuxer and HEVC decoder (V4L2 request hwaccel, DRM PRIME
//! frames), FFmpeg's `spdif` muxer or its audio decoders with libswresample, and ALSA's HDMI
//! PCM. Safe code over `ff` and `alsa`.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tern_core::chapters::Chapter;
use tern_core::iec61937::{self, Codec, Eld, WireFormat};
use tern_core::mode::FrameRate;
use tern_core::pcm::{self, FrameKind, PcmPlan, Priming, Speaker};
use tern_core::settings::{AudioPause, Settings};
use tern_core::status::Dynamic;
use tern_display::{ColorEncoding, ColorRange, PrimeDesc, PrimeFrame, PrimeObject, PrimePlane};

use crate::alsa::{self, PcmState};
use crate::backend::*;
use crate::ff;

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("media: {}", format!($($arg)*)) };
}

fn merr(e: impl std::fmt::Display) -> MediaError {
    MediaError(e.to_string())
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
}

impl HwBackend {
    /// Checks the FFmpeg shim and makes the DRM device context the hardware decoder needs.
    pub fn new(settings: &Settings) -> Result<HwBackend, MediaError> {
        ff::init(&settings.ffmpeg_log).map_err(MediaError)?;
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
        Ok(HwBackend { hw })
    }
}

impl Backend for HwBackend {
    type Packet = ff::Packet;
    type Params = Arc<ff::Params>;
    type Demuxer = HwDemuxer;
    type Decoder = HwDecoder;
    type Sink = HwSink;

    fn open(&self, path: &Path) -> Result<HwDemuxer, MediaError> {
        HwDemuxer::open(path)
    }

    fn decoder(
        &self,
        params: &Arc<ff::Params>,
        settings: &Settings,
    ) -> Result<HwDecoder, MediaError> {
        let dec = ff::Decoder::open(
            params,
            self.hw.as_deref(),
            settings.decode_threads,
            settings.extra_hw_frames,
        )
        .map_err(merr)?;
        Ok(HwDecoder {
            dec,
            tb: (params.info.tb_num, params.info.tb_den),
            threads: settings.decode_threads,
            extra: settings.extra_hw_frames,
            sar: (params.info.sar_num, params.info.sar_den),
        })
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
                    String::new(),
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
                let what = plan.to_string();
                let (rate, channels, downmix) = (plan.rate, plan.channels, plan.downmix.clone());
                let packer = Packer::Pcm(Box::new(PcmDecoder {
                    dec,
                    plan,
                    order,
                    tb: (params.info.tb_num, params.info.tb_den),
                    swr: None,
                    refused: None,
                    priming: Priming::default(),
                }));
                (pcm, packer, rate, channels, downmix, what)
            }
        };
        let frame_bytes = usize::from(channels.max(1)) * pcm.config.format.bytes();
        Ok(HwSink {
            pcm,
            packer,
            params: params.clone(),
            rate,
            channels,
            downmix,
            what,
            frame_bytes,
            pending: Vec::with_capacity(256 * 1024),
            pos: 0,
            last_err: None,
            hw_pause: settings.audio_pause == AudioPause::Auto,
        })
    }

    fn eld(&self, settings: &Settings) -> Result<Vec<u8>, MediaError> {
        alsa::read_eld(&settings.alsa_card).map_err(merr)
    }
}

pub struct HwDemuxer {
    input: ff::Input,
    info: MediaInfo,
    tbs: Vec<(usize, (i32, i32))>,
    selected: (Option<usize>, Option<usize>),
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

impl HwDemuxer {
    fn open(path: &Path) -> Result<HwDemuxer, MediaError> {
        let input = ff::Input::open(path).map_err(merr)?;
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
                chapters,
            },
            tbs,
            selected: (None, None),
        })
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
        let all: Vec<usize> = self.tbs.iter().map(|(i, _)| *i).collect();
        for i in all {
            self.input
                .set_discard(i, Some(i) != video && Some(i) != audio);
        }
    }

    fn read(&mut self) -> Result<Option<(PacketMeta, ff::Packet)>, MediaError> {
        loop {
            let Some(pkt) = self.input.read().map_err(merr)? else {
                return Ok(None);
            };
            let i = pkt.info();
            let stream = i.stream_index.max(0) as usize;
            if Some(stream) != self.selected.0 && Some(stream) != self.selected.1 {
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
}

pub struct HwDecoder {
    dec: ff::Decoder,
    tb: (i32, i32),
    threads: u32,
    extra: u32,
    sar: (i32, i32),
}

/// A decoded frame on its way to the display: the descriptor's fds stay valid while `frame`
/// holds the decoder's buffer.
struct HwFrame {
    #[allow(dead_code)] // held for its buffer, never read
    frame: ff::Frame,
    desc: PrimeDesc,
}

impl PrimeFrame for HwFrame {
    fn desc(&self) -> &PrimeDesc {
        &self.desc
    }
}

impl HwDecoder {
    fn to_decoded(&self, frame: ff::Frame) -> Result<Decoded, MediaError> {
        let c = ff::consts();
        let i = frame.info();
        let Some(d) = frame.drm() else {
            return Err(MediaError(format!(
                "the decoder gave a {} frame, not DRM PRIME: no hardware path (rpi-hevc-dec loaded? a DMA heap?)",
                ff::pix_fmt_name(i.format)
            )));
        };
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
        let encoding = if i.colorspace == c.spc_bt2020_ncl || i.colorspace == c.spc_bt2020_cl {
            ColorEncoding::Bt2020
        } else if i.colorspace == c.spc_bt709 {
            ColorEncoding::Bt709
        } else if i.colorspace == c.spc_bt470bg || i.colorspace == c.spc_smpte170m {
            ColorEncoding::Bt601
        } else if i.color_trc == c.trc_pq || i.color_trc == c.trc_hlg {
            ColorEncoding::Bt2020
        } else if i.height >= 720 {
            ColorEncoding::Bt709
        } else {
            ColorEncoding::Bt601
        };
        let sar = if i.sar_num > 0 && i.sar_den > 0 {
            (i.sar_num as u32, i.sar_den as u32)
        } else if self.sar.0 > 0 && self.sar.1 > 0 {
            (self.sar.0 as u32, self.sar.1 as u32)
        } else {
            (1, 1)
        };
        let desc = PrimeDesc {
            objects,
            format: d.format,
            planes,
            width: i.width.max(0) as u32,
            height: i.height.max(0) as u32,
            crop_left: i.crop_left.min(u64::from(u32::MAX)) as u32,
            crop_top: i.crop_top.min(u64::from(u32::MAX)) as u32,
            sar,
            encoding,
            range: if i.color_range == c.range_jpeg {
                ColorRange::Full
            } else {
                ColorRange::Limited
            },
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
            frame: Box::new(HwFrame { frame, desc }),
        })
    }
}

impl VideoDecoder for HwDecoder {
    type Packet = ff::Packet;

    fn send(&mut self, pkt: Option<&ff::Packet>) -> Result<bool, MediaError> {
        self.dec.send(pkt).map_err(merr)
    }

    fn receive(&mut self) -> Result<Received, MediaError> {
        match self.dec.receive().map_err(merr)? {
            ff::Received::Again => Ok(Received::Again),
            ff::Received::Eof => Ok(Received::Eof),
            ff::Received::Frame(f) => self.to_decoded(f).map(Received::Frame),
        }
    }

    fn flush(&mut self) {
        self.dec.flush();
    }

    fn describe(&self) -> String {
        let (fmt, sw) = self.dec.formats();
        format!(
            "hevc, output {fmt} (sw {sw}; set at the first get_format), {} threads, extra_hw_frames {}",
            self.threads, self.extra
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
            out.resize(out.len() + silence as usize * self.frame_bytes(), 0);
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
    downmix: String,
    /// The output, for the log.
    what: String,
    frame_bytes: usize,
    pending: Vec<u8>,
    pos: usize,
    last_err: Option<alsa::AlsaError>,
    hw_pause: bool,
}

impl HwSink {
    fn frame_bytes(&self) -> usize {
        self.frame_bytes
    }
}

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

    fn downmix(&self) -> String {
        self.downmix.clone()
    }

    fn pack(&mut self, mut pkt: ff::Packet, silence: u64) -> Result<(), MediaError> {
        let fb = self.frame_bytes();
        let HwSink {
            packer, pending, ..
        } = self;
        let start = pending.len();
        match packer {
            Packer::Spdif { spdif, .. } => {
                spdif.write(&mut pkt).map_err(merr)?;
                spdif.take_output(pending);
            }
            Packer::Pcm(d) => {
                if let Err(e) = d.decode(&pkt, pending) {
                    pending.truncate(start);
                    return Err(e);
                }
            }
        }
        let mut got = start..pending.len();
        if silence > 0 {
            // before what this packet produced: what it completed plays after the zeros
            let bytes = (silence as usize).saturating_mul(fb).min(16 << 20);
            pending.splice(got.start..got.start, std::iter::repeat_n(0u8, bytes));
            got = got.start + bytes..got.end + bytes;
        }
        if let Packer::Spdif {
            wire, burst_logged, ..
        } = packer
            && !*burst_logged
            && got.len() >= iec61937::BURST_HEADER_BYTES
        {
            *burst_logged = true;
            let n = wire.burst_bytes().unwrap_or(got.len()).min(got.len());
            let first = &pending[got.start..got.start + n];
            match iec61937::check_burst(wire, first) {
                Ok(h) => log!("first IEC 61937 burst: {h:?}, {} bytes out", got.len()),
                Err(e) => log!(
                    "the first burst doesn't look like {}: {e:?}",
                    wire.codec.name()
                ),
            }
        }
        Ok(())
    }

    fn pending_bytes(&self) -> usize {
        let fb = self.frame_bytes();
        (self.pending.len() - self.pos) / fb * fb
    }

    fn write(&mut self) -> Result<usize, SinkError> {
        let fb = self.frame_bytes();
        let end = self.pos + self.pending_bytes();
        match self.pcm.write(&self.pending[self.pos..end]) {
            Ok(n) => {
                self.pos += n * fb;
                if self.pos == self.pending.len() {
                    self.pending.clear();
                    self.pos = 0;
                } else if self.pos > 512 * 1024 {
                    self.pending.drain(..self.pos);
                    self.pos = 0;
                }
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
        self.pending.clear();
        self.pos = 0;
        self.last_err = None;
        Ok(())
    }

    fn recover(&mut self) -> Result<(), MediaError> {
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

    fn describe(&self) -> String {
        let c = &self.pcm.config;
        let rate = u64::from(c.rate.max(1));
        format!(
            "{} {} {} Hz {} ch ({}), buffer {} frames ({} ms), period {} frames ({} ms), boundary {}, hardware pause {}",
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
