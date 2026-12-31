// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Binding module: libavformat, libavcodec, libavfilter, libswscale, libswresample and
//! libavutil, for the Pi only (`cfg(tern_hw)`).
//!
//! No FFmpeg struct is declared here: every FFmpeg type is an opaque pointer, and fields are
//! read and written through csrc/ffshim.c, compiled against the sysroot's headers at every
//! build. The shim's plain result structs are mirrored below and their sizes checked against
//! the shim's at [`init`]. Function prototypes are FFmpeg's public API (stable within a major
//! version; enums passed as `c_int`, which is how the C ABI passes them).

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::fmt;
use std::io::Write as _;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use tern_core::pcm::FrameKind;
use tern_core::status::Threading;

use tern_core::chapters;
use tern_core::hdr::{ContentLight, MasteringDisplay, Rational};
use tern_core::readonly::MediaFile;
use tern_core::tag;

use crate::fflog::{self, LineJoiner, LogLimiter};
use crate::formats;
use crate::soft::{self, PixFmt, SrcPlane};
use tern_display::formats::Layout;

#[repr(C)]
struct AVFormatContext {
    _o: [u8; 0],
}
#[repr(C)]
struct AVCodecContext {
    _o: [u8; 0],
}
#[repr(C)]
struct AVCodecParameters {
    _o: [u8; 0],
}
#[repr(C)]
struct AVCodec {
    _o: [u8; 0],
}
#[repr(C)]
struct AVPacket {
    _o: [u8; 0],
}
#[repr(C)]
struct AVFrame {
    _o: [u8; 0],
}
#[repr(C)]
struct AVBufferRef {
    _o: [u8; 0],
}
#[repr(C)]
struct AVIOContext {
    _o: [u8; 0],
}
#[repr(C)]
struct AVDictionary {
    _o: [u8; 0],
}
#[repr(C)]
struct SwrContext {
    _o: [u8; 0],
}
#[repr(C)]
struct SwsContext {
    _o: [u8; 0],
}
#[repr(C)]
struct AVSubtitle {
    _o: [u8; 0],
}
#[repr(C)]
struct DeintGraph {
    _o: [u8; 0],
}

/// csrc/ffshim.c `struct tern_ff_consts`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Consts {
    pub nopts: i64,
    pub averror_eof: c_int,
    pub averror_eagain: c_int,
    pub pix_drm_prime: c_int,
    pub pix_none: c_int,
    pub codec_hevc: c_int,
    pub codec_ac3: c_int,
    pub codec_eac3: c_int,
    pub codec_truehd: c_int,
    pub codec_mlp: c_int,
    pub codec_dts: c_int,
    pub media_video: c_int,
    pub media_audio: c_int,
    pub hwdevice_drm: c_int,
    pub trc_pq: c_int,
    pub trc_hlg: c_int,
    pub spc_bt709: c_int,
    pub spc_bt2020_ncl: c_int,
    pub spc_bt2020_cl: c_int,
    pub spc_bt470bg: c_int,
    pub spc_smpte170m: c_int,
    pub range_jpeg: c_int,
    pub frame_flag_corrupt: c_int,
    pub frame_flag_key: c_int,
    pub frame_flag_interlaced: c_int,
    pub frame_flag_tff: c_int,
    pub pkt_flag_key: c_int,
    pub seek_backward: c_int,
    pub profile_dts_hd_hra: c_int,
    pub profile_dts_hd_ma: c_int,
    pub profile_dts_hd_ma_x: c_int,
    pub profile_dts_hd_ma_x_imax: c_int,
    pub profile_eac3_atmos: c_int,
    pub profile_truehd_atmos: c_int,
    pub profile_dts_express: c_int,
    pub sample_fmt_s32: c_int,
    pub disposition_default: c_int,
    pub disposition_comment: c_int,
    pub disposition_hearing_impaired: c_int,
    pub disposition_visual_impaired: c_int,
    pub disposition_descriptions: c_int,
    pub discard_all: c_int,
    pub discard_default: c_int,
    pub discard_nonref: c_int,
    pub discard_nonkey: c_int,
    pub log_quiet: c_int,
    pub log_error: c_int,
    pub log_warning: c_int,
    pub log_info: c_int,
    pub log_verbose: c_int,
    pub log_debug: c_int,
    pub media_subtitle: c_int,
    pub disposition_forced: c_int,
}

/// csrc/ffshim.c `struct tern_ff_stream`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct StreamInfo {
    pub start_time: i64,
    pub duration: i64,
    pub bit_rate: i64,
    /// The native channel mask (`AV_CH_*`); 0 for other orders.
    pub ch_mask: u64,
    pub index: c_int,
    pub tb_num: c_int,
    pub tb_den: c_int,
    pub avg_num: c_int,
    pub avg_den: c_int,
    pub guess_num: c_int,
    pub guess_den: c_int,
    pub disposition: c_int,
    pub codec_type: c_int,
    pub codec_id: c_int,
    pub width: c_int,
    pub height: c_int,
    pub format: c_int,
    pub bits_per_raw_sample: c_int,
    pub profile: c_int,
    pub sample_rate: c_int,
    pub channels: c_int,
    pub color_range: c_int,
    pub color_primaries: c_int,
    pub color_trc: c_int,
    pub color_space: c_int,
    pub sar_num: c_int,
    pub sar_den: c_int,
}

/// csrc/ffshim.c `struct tern_ff_mastering`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct RawMastering {
    prim: [[[c_int; 2]; 2]; 3],
    white: [[c_int; 2]; 2],
    min_lum: [c_int; 2],
    max_lum: [c_int; 2],
    has_primaries: c_int,
    has_luminance: c_int,
}

/// csrc/ffshim.c `struct tern_ff_sub`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct SubInfo {
    pub pts: i64,
    pub start_ms: u32,
    pub end_ms: u32,
    pub num_rects: c_int,
    pub width: c_int,
    pub height: c_int,
    pad: c_int,
}

/// csrc/ffshim.c `struct tern_ff_sub_rect`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct RawSubRect {
    data: *const u8,
    palette: *const u32,
    ass: *const c_char,
    kind: c_int,
    x: c_int,
    y: c_int,
    w: c_int,
    h: c_int,
    linesize: c_int,
    nb_colors: c_int,
    flags: c_int,
}

impl Default for RawSubRect {
    fn default() -> Self {
        RawSubRect {
            data: ptr::null(),
            palette: ptr::null(),
            ass: ptr::null(),
            kind: 0,
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            linesize: 0,
            nb_colors: 0,
            flags: 0,
        }
    }
}

/// csrc/ffshim.c `struct tern_ff_packet`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PacketInfo {
    pub pts: i64,
    pub dts: i64,
    pub duration: i64,
    pub stream_index: c_int,
    pub flags: c_int,
    pub size: c_int,
    pad: c_int,
}

/// csrc/ffshim.c `struct tern_ff_frame`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameInfo {
    pub pts: i64,
    pub best_effort: i64,
    pub duration: i64,
    pub crop_left: u64,
    pub crop_top: u64,
    pub crop_right: u64,
    pub crop_bottom: u64,
    pub format: c_int,
    pub width: c_int,
    pub height: c_int,
    pub flags: c_int,
    pub color_range: c_int,
    pub color_primaries: c_int,
    pub color_trc: c_int,
    pub colorspace: c_int,
    pub sar_num: c_int,
    pub sar_den: c_int,
    pub pict_type: c_int,
    /// Extra fields to show the frame for (soft telecine); the player ignores it.
    pub repeat_pict: c_int,
}

/// csrc/ffshim.c `struct tern_ff_planes`: a software frame's planes.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct RawPlanes {
    data: [*const u8; 4],
    linesize: [c_int; 4],
    rows: [c_int; 4],
    row_bytes: [c_int; 4],
    nb_planes: c_int,
    pad: c_int,
}

impl Default for RawPlanes {
    fn default() -> Self {
        RawPlanes {
            data: [ptr::null(); 4],
            linesize: [0; 4],
            rows: [0; 4],
            row_bytes: [0; 4],
            nb_planes: 0,
            pad: 0,
        }
    }
}

/// csrc/ffshim.c `struct tern_ff_pix`: a pixel format sorted for src/soft.rs.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PixInfo {
    pub code: c_int,
    pub depth: c_int,
    pub rgb: c_int,
    /// A `yuvj` format (full range by its name).
    pub jpeg: c_int,
    /// A hardware format (DRM PRIME): no planes to read.
    pub hw: c_int,
    pad: c_int,
}

impl PixInfo {
    pub fn kind(&self) -> PixFmt {
        PixFmt::from_code(self.code, self.depth, self.rgb != 0)
    }
}

/// csrc/ffshim.c `struct tern_ff_audio`: a decoded audio frame.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct AudioInfo {
    pub pts: i64,
    pub best_effort: i64,
    pub nb_samples: c_int,
    pub sample_rate: c_int,
    pub format: c_int,
    pub nb_channels: c_int,
    /// FFmpeg channel ids in the frame's order (the first 16).
    pub chan: [c_int; 16],
}

impl AudioInfo {
    /// The channels in order (at most 16).
    pub fn layout(&self) -> Vec<i32> {
        self.chan[..(self.nb_channels.clamp(0, 16) as usize)].to_vec()
    }
}

/// csrc/ffshim.c `struct tern_ff_drm`: layer 0 of an `AVDRMFrameDescriptor`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DrmInfo {
    pub size: [u64; 4],
    pub modifier: [u64; 4],
    pub plane_offset: [i64; 4],
    pub plane_pitch: [i64; 4],
    pub nb_objects: c_int,
    pub fd: [c_int; 4],
    pub nb_layers: c_int,
    pub format: u32,
    pub nb_planes: c_int,
    pub plane_object: [c_int; 4],
}

type WriteFn = unsafe extern "C" fn(*mut c_void, *const u8, c_int) -> c_int;
type LogFn = unsafe extern "C" fn(c_int, *const c_char);

unsafe extern "C" {
    // the shim
    fn tern_ff_sizeof(which: c_int) -> usize;
    fn tern_ff_consts(c: *mut Consts);
    fn tern_ff_fmt_nb_streams(s: *const AVFormatContext) -> c_int;
    fn tern_ff_fmt_duration(s: *const AVFormatContext) -> i64;
    fn tern_ff_fmt_start_time(s: *const AVFormatContext) -> i64;
    fn tern_ff_fmt_name(s: *const AVFormatContext) -> *const c_char;
    fn tern_ff_fmt_set_pb(s: *mut AVFormatContext, pb: *mut AVIOContext);
    fn tern_ff_stream_codecpar(s: *mut AVFormatContext, i: c_int) -> *mut AVCodecParameters;
    fn tern_ff_stream_info(s: *mut AVFormatContext, i: c_int, o: *mut StreamInfo) -> c_int;
    fn tern_ff_stream_set_discard(s: *mut AVFormatContext, i: c_int, discard: c_int);
    fn tern_ff_stream_tag(s: *const AVFormatContext, i: c_int, key: *const c_char)
    -> *const c_char;
    fn tern_ff_fmt_nb_chapters(s: *const AVFormatContext) -> c_int;
    fn tern_ff_chapter(
        s: *const AVFormatContext,
        i: c_int,
        start_us: *mut i64,
        title: *mut *const c_char,
    ) -> c_int;
    fn tern_ff_log_to(sink: LogFn);
    fn tern_ff_par_mastering(p: *const AVCodecParameters, o: *mut RawMastering) -> c_int;
    fn tern_ff_par_cll(p: *const AVCodecParameters, cll: *mut c_uint, fall: *mut c_uint) -> c_int;
    fn tern_ff_par_dovi(p: *const AVCodecParameters) -> c_int;
    fn tern_ff_par_dovi_level(p: *const AVCodecParameters) -> c_int;
    fn tern_ff_packet_data(p: *const AVPacket, size: *mut c_int) -> *const u8;
    fn tern_ff_packet_hdr10plus(p: *const AVPacket) -> c_int;
    fn tern_ff_packet_fill(p: *mut AVPacket, data: *const u8, size: c_int, pts: i64) -> c_int;
    fn tern_ff_par_subtitle(
        par: *mut AVCodecParameters,
        codec_id: c_int,
        extra: *const u8,
        size: c_int,
    ) -> c_int;
    fn tern_ff_frame_mastering(f: *const AVFrame, o: *mut RawMastering) -> c_int;
    fn tern_ff_frame_cll(f: *const AVFrame, cll: *mut c_uint, fall: *mut c_uint) -> c_int;
    fn tern_ff_packet_info(p: *const AVPacket, o: *mut PacketInfo);
    fn tern_ff_packet_for_muxer(p: *mut AVPacket, index: c_int, ts: i64);
    fn tern_ff_frame_info(f: *const AVFrame, o: *mut FrameInfo);
    fn tern_ff_frame_drm(f: *const AVFrame, o: *mut DrmInfo) -> c_int;
    fn tern_ff_decoder_setup(
        ctx: *mut AVCodecContext,
        hw: *mut AVBufferRef,
        threads: c_int,
        extra_hw_frames: c_int,
        tb_num: c_int,
        tb_den: c_int,
    ) -> c_int;
    fn tern_ff_decoder_pix_fmt(ctx: *const AVCodecContext) -> c_int;
    fn tern_ff_decoder_sw_pix_fmt(ctx: *const AVCodecContext) -> c_int;
    fn tern_ff_hevc_drm_hwaccel() -> c_int;
    fn tern_ff_soft_decoder(codec_id: c_int) -> *const AVCodec;
    fn tern_ff_codec_name(c: *const AVCodec) -> *const c_char;
    fn tern_ff_codec_id(name: *const c_char) -> c_int;
    fn tern_ff_decoder_threading(ctx: *const AVCodecContext, count: *mut c_int, kind: *mut c_int);
    fn tern_ff_codec_threads(c: *const AVCodec) -> c_int;
    fn tern_ff_soft_decoder_setup(
        ctx: *mut AVCodecContext,
        threads: c_int,
        tb_num: c_int,
        tb_den: c_int,
    ) -> c_int;
    fn tern_ff_decoder_catch_up(ctx: *mut AVCodecContext, level: c_int);
    fn tern_ff_pix_kind(fmt: c_int, o: *mut PixInfo) -> c_int;
    fn tern_ff_frame_planes(f: *const AVFrame, o: *mut RawPlanes) -> c_int;
    fn tern_ff_sws_new(fmt: c_int, width: c_int, height: c_int, target: c_int) -> *mut SwsContext;
    fn tern_ff_sws_convert(
        s: *mut SwsContext,
        f: *const AVFrame,
        dst: *mut u8,
        offset: *const u32,
        pitch: *const u32,
    ) -> c_int;
    fn tern_ff_sws_free(s: *mut SwsContext);
    fn tern_ff_deint_new(
        out: *mut *mut DeintGraph,
        f: *const AVFrame,
        tb_num: c_int,
        tb_den: c_int,
        rate_num: c_int,
        rate_den: c_int,
        threads: c_int,
        out_tb_num: *mut c_int,
        out_tb_den: *mut c_int,
    ) -> c_int;
    fn tern_ff_deint_push(d: *mut DeintGraph, f: *mut AVFrame) -> c_int;
    fn tern_ff_deint_pull(d: *mut DeintGraph, f: *mut AVFrame) -> c_int;
    fn tern_ff_deint_free(d: *mut *mut DeintGraph);
    fn tern_ff_has_bwdif() -> c_int;
    fn swscale_version() -> c_uint;
    fn tern_ff_avio_writer(opaque: *mut c_void, write: WriteFn, size: c_int) -> *mut AVIOContext;
    fn tern_ff_avio_free(pb: *mut *mut AVIOContext);
    fn tern_ff_fmt_refuse_io(s: *mut AVFormatContext);
    fn tern_ff_open_input_fd(
        ps: *mut *mut AVFormatContext,
        ppb: *mut *mut AVIOContext,
        fd: c_int,
        name: *const c_char,
        formats: *const c_char,
        refused: *mut c_char,
        refused_len: c_int,
    ) -> c_int;
    fn tern_ff_avio_close(pb: *mut *mut AVIOContext);
    fn tern_ff_open_input_mem(
        s: *mut *mut AVFormatContext,
        pb: *mut *mut AVIOContext,
        data: *const u8,
        size: i64,
        name: *const c_char,
        format: *const c_char,
        formats: *const c_char,
    ) -> c_int;
    fn tern_ff_avio_mem_close(pb: *mut *mut AVIOContext);
    fn tern_ff_attachment(
        s: *const AVFormatContext,
        i: c_int,
        data: *mut *const u8,
        size: *mut c_int,
        filename: *mut *const c_char,
        mimetype: *mut *const c_char,
    ) -> c_int;
    fn tern_ff_spdif_stream(oc: *mut AVFormatContext, par: *const AVCodecParameters) -> c_int;
    fn tern_ff_audio_info(f: *const AVFrame, o: *mut AudioInfo);
    fn tern_ff_dict_key(m: *const AVDictionary, i: c_int) -> *const c_char;
    fn tern_ff_audio_decoder_setup(ctx: *mut AVCodecContext, tb_num: c_int, tb_den: c_int)
    -> c_int;
    fn tern_ff_swr_new(
        f: *const AVFrame,
        out_rate: c_int,
        out_channels: c_int,
        matrix: *const f64,
        err: *mut c_int,
    ) -> *mut SwrContext;
    fn tern_ff_swr_out_samples(s: *mut SwrContext, in_samples: c_int) -> c_int;
    fn tern_ff_swr_convert(
        s: *mut SwrContext,
        f: *const AVFrame,
        out: *mut u8,
        cap: c_int,
    ) -> c_int;
    fn tern_ff_swr_free(s: *mut *mut SwrContext);
    fn tern_ff_sub_alloc() -> *mut AVSubtitle;
    fn tern_ff_sub_free(sub: *mut *mut AVSubtitle);
    fn tern_ff_sub_decode(
        ctx: *mut AVCodecContext,
        sub: *mut AVSubtitle,
        pkt: *const AVPacket,
        got: *mut c_int,
        o: *mut SubInfo,
    ) -> c_int;
    fn tern_ff_sub_rect(sub: *const AVSubtitle, i: c_int, o: *mut RawSubRect) -> c_int;
    fn tern_ff_sub_header(ctx: *const AVCodecContext, size: *mut c_int) -> *const u8;
    fn av_get_sample_fmt_name(fmt: c_int) -> *const c_char;

    // FFmpeg's API
    fn av_log_set_level(level: c_int);
    fn av_strerror(errnum: c_int, buf: *mut c_char, size: usize) -> c_int;
    fn av_get_pix_fmt_name(fmt: c_int) -> *const c_char;
    fn avcodec_get_name(id: c_int) -> *const c_char;
    fn avcodec_profile_name(id: c_int, profile: c_int) -> *const c_char;
    fn avformat_find_stream_info(
        ic: *mut AVFormatContext,
        options: *mut *mut AVDictionary,
    ) -> c_int;
    fn avformat_close_input(s: *mut *mut AVFormatContext);
    fn av_find_best_stream(
        ic: *mut AVFormatContext,
        kind: c_int,
        wanted: c_int,
        related: c_int,
        decoder: *mut *const AVCodec,
        flags: c_int,
    ) -> c_int;
    fn av_read_frame(s: *mut AVFormatContext, pkt: *mut AVPacket) -> c_int;
    fn avformat_seek_file(
        s: *mut AVFormatContext,
        stream: c_int,
        min_ts: i64,
        ts: i64,
        max_ts: i64,
        flags: c_int,
    ) -> c_int;
    fn avformat_alloc_output_context2(
        ctx: *mut *mut AVFormatContext,
        oformat: *const c_void,
        format_name: *const c_char,
        filename: *const c_char,
    ) -> c_int;
    fn avformat_free_context(s: *mut AVFormatContext);
    fn avformat_write_header(s: *mut AVFormatContext, options: *mut *mut AVDictionary) -> c_int;
    fn av_write_frame(s: *mut AVFormatContext, pkt: *mut AVPacket) -> c_int;
    fn av_dict_set(
        pm: *mut *mut AVDictionary,
        key: *const c_char,
        value: *const c_char,
        flags: c_int,
    ) -> c_int;
    fn av_dict_free(m: *mut *mut AVDictionary);
    fn avio_flush(s: *mut AVIOContext);
    fn avcodec_parameters_alloc() -> *mut AVCodecParameters;
    fn avcodec_parameters_copy(dst: *mut AVCodecParameters, src: *const AVCodecParameters)
    -> c_int;
    fn avcodec_parameters_free(p: *mut *mut AVCodecParameters);
    fn avcodec_parameters_to_context(
        ctx: *mut AVCodecContext,
        par: *const AVCodecParameters,
    ) -> c_int;
    fn avcodec_find_decoder(id: c_int) -> *const AVCodec;
    fn avcodec_alloc_context3(codec: *const AVCodec) -> *mut AVCodecContext;
    fn avcodec_open2(
        ctx: *mut AVCodecContext,
        codec: *const AVCodec,
        options: *mut *mut AVDictionary,
    ) -> c_int;
    fn avcodec_free_context(ctx: *mut *mut AVCodecContext);
    fn avcodec_send_packet(ctx: *mut AVCodecContext, pkt: *const AVPacket) -> c_int;
    fn avcodec_receive_frame(ctx: *mut AVCodecContext, frame: *mut AVFrame) -> c_int;
    fn avcodec_flush_buffers(ctx: *mut AVCodecContext);
    fn av_packet_alloc() -> *mut AVPacket;
    fn av_packet_free(pkt: *mut *mut AVPacket);
    fn av_frame_alloc() -> *mut AVFrame;
    fn av_frame_free(frame: *mut *mut AVFrame);
    fn av_hwdevice_ctx_create(
        device: *mut *mut AVBufferRef,
        kind: c_int,
        name: *const c_char,
        opts: *mut AVDictionary,
        flags: c_int,
    ) -> c_int;
    fn av_buffer_unref(buf: *mut *mut AVBufferRef);
}

/// An FFmpeg error: what was tried and FFmpeg's code and text.
#[derive(Debug, Clone)]
pub struct FfError {
    pub what: String,
    pub code: i32,
}

impl fmt::Display for FfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {} ({})", self.what, err_text(self.code), self.code)
    }
}

impl std::error::Error for FfError {}

fn err(what: impl Into<String>, code: c_int) -> FfError {
    FfError {
        what: what.into(),
        code,
    }
}

/// FFmpeg's `AVERROR_DEMUXER_NOT_FOUND` (`FFERRTAG(0xF8, 'D', 'E', 'M')`): not an errno,
/// so a refused format is "not media" to the player (`backend::open_failure`).
const DEMUXER_NOT_FOUND: c_int = -0x4D45_44F8;

fn check(what: &str, code: c_int) -> Result<c_int, FfError> {
    if code < 0 {
        Err(err(what, code))
    } else {
        Ok(code)
    }
}

/// FFmpeg's text for an error code.
pub fn err_text(code: c_int) -> String {
    let mut buf = [0 as c_char; 128];
    // SAFETY: `buf` is writable for its length; av_strerror NUL-terminates within it.
    let r = unsafe { av_strerror(code, buf.as_mut_ptr(), buf.len()) };
    if r < 0 {
        return format!("error {code}");
    }
    // SAFETY: NUL-terminated by av_strerror within `buf`.
    unsafe { CStr::from_ptr(buf.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

fn cstr_or(p: *const c_char, default: &str) -> String {
    cstr_prefix(p, default, usize::MAX)
}

/// At most `max_bytes` of the C string at `p` (lossy UTF-8), `default` when null.
fn cstr_prefix(p: *const c_char, default: &str, max_bytes: usize) -> String {
    if p.is_null() {
        return default.to_string();
    }
    // SAFETY: the callers pass a NUL-terminated string valid for this call (a static name,
    // or a tag or title owned by an open context they hold), or null, handled above; it is
    // copied here before they go on.
    let bytes = unsafe { CStr::from_ptr(p) }.to_bytes();
    String::from_utf8_lossy(&bytes[..bytes.len().min(max_bytes)]).into_owned()
}

/// A tag or title from the file, bounded and cleaned (`tern_core::tag`): at most four bytes
/// a character are read of it.
fn tag_text(p: *const c_char) -> String {
    tag::clean(&cstr_prefix(p, "", tag::MAX_CHARS * 4), tag::MAX_CHARS)
}

/// A pixel format's name ("drm_prime", "nv12").
pub fn pix_fmt_name(fmt: c_int) -> String {
    // SAFETY: returns a static name or null for an unknown format.
    cstr_or(unsafe { av_get_pix_fmt_name(fmt) }, "unknown")
}

/// A codec id's name ("hevc", "truehd").
pub fn codec_name(id: c_int) -> String {
    // SAFETY: returns a static name ("unknown_codec" for an unknown id).
    cstr_or(unsafe { avcodec_get_name(id) }, "unknown")
}

/// A codec's profile's name ("Main 10", "DTS-HD MA + DTS:X"); none for an unknown profile.
pub fn profile_name(id: c_int, profile: c_int) -> Option<String> {
    // SAFETY: looks up a static table; returns a static name or null for any id and profile.
    let p = unsafe { avcodec_profile_name(id, profile) };
    (!p.is_null()).then(|| cstr_or(p, ""))
}

/// Whether this FFmpeg has a decoder for the codec id.
pub fn has_decoder(id: c_int) -> bool {
    // SAFETY: looks up a static codec table; any id is fine.
    !unsafe { avcodec_find_decoder(id) }.is_null()
}

pub fn sample_fmt_name(fmt: c_int) -> String {
    // SAFETY: returns a static string or null for an unknown format.
    cstr_or(unsafe { av_get_sample_fmt_name(fmt) }, "?")
}

static CONSTS: OnceLock<Result<Consts, String>> = OnceLock::new();

/// Checks the shim against this file and reads FFmpeg's constants; sets FFmpeg's log level.
/// Call once before anything else here; later calls return the same result.
pub fn init(log_level: &str) -> Result<Consts, String> {
    let c = CONSTS
        .get_or_init(|| {
            let want = [
                std::mem::size_of::<Consts>(),
                std::mem::size_of::<StreamInfo>(),
                std::mem::size_of::<RawMastering>(),
                std::mem::size_of::<PacketInfo>(),
                std::mem::size_of::<FrameInfo>(),
                std::mem::size_of::<DrmInfo>(),
                std::mem::size_of::<AudioInfo>(),
                std::mem::size_of::<RawPlanes>(),
                std::mem::size_of::<PixInfo>(),
                std::mem::size_of::<SubInfo>(),
                std::mem::size_of::<RawSubRect>(),
            ];
            for (i, &w) in want.iter().enumerate() {
                // SAFETY: a pure function of its argument.
                let got = unsafe { tern_ff_sizeof(i as c_int) };
                if got != w {
                    return Err(format!(
                        "ffshim struct {i} is {got} bytes in C and {w} in Rust: rebuild both"
                    ));
                }
            }
            let mut c = Consts::default();
            // SAFETY: `c` has the layout checked above; the shim only writes it.
            unsafe { tern_ff_consts(&mut c) };
            // SAFETY: `log_line` is a function for the life of the process, safe to call from
            // any thread at any time (it only locks this module's own state).
            unsafe { tern_ff_log_to(log_line) };
            Ok(c)
        })
        .clone()?;
    let level = match log_level {
        "quiet" => c.log_quiet,
        "error" => c.log_error,
        "info" => c.log_info,
        "verbose" => c.log_verbose,
        "debug" => c.log_debug,
        _ => c.log_warning,
    };
    // SAFETY: sets a global int; FFmpeg reads it atomically enough for logging.
    unsafe { av_log_set_level(level) };
    limit(|now, l| l.set_capped(now, fflog::caps_apply(log_level)));
    Ok(c)
}

/// The rate limit for FFmpeg's lines (src/fflog.rs), and when this process started.
static LOG: Mutex<Option<(Instant, LogLimiter)>> = Mutex::new(None);

thread_local! {
    /// A line FFmpeg logs in parts, on this thread.
    static PARTS: RefCell<LineJoiner> = RefCell::new(LineJoiner::default());
}

/// To stderr (the journal), ignoring a failed write: this runs inside FFmpeg's callback,
/// where a panic (`eprintln!`'s on a broken stderr) would abort.
fn log_out(lines: Vec<String>) {
    let mut err = std::io::stderr().lock();
    for l in lines {
        let _ = writeln!(err, "ffmpeg: {l}");
    }
}

fn limit(f: impl FnOnce(Duration, &mut LogLimiter) -> Vec<String>) {
    let lines = {
        let mut g = LOG.lock().unwrap_or_else(|e| e.into_inner());
        let (start, limiter) = g.get_or_insert_with(|| (Instant::now(), LogLimiter::new()));
        f(start.elapsed(), limiter)
    };
    log_out(lines);
}

/// FFmpeg's log callback's sink (csrc/ffshim.c `tern_ff_log_to`): one formatted part of a
/// line, from any of FFmpeg's threads.
unsafe extern "C" fn log_line(_level: c_int, part: *const c_char) {
    if part.is_null() {
        return;
    }
    // SAFETY: the shim passes its own NUL-terminated buffer, valid for this call.
    let part = unsafe { CStr::from_ptr(part) }.to_string_lossy();
    // a thread's joiner is gone while the thread exits: the part is a line of its own then
    let line = PARTS
        .try_with(|j| j.borrow_mut().part(&part))
        .unwrap_or_else(|_| Some(part.trim_end().to_string()));
    if let Some(line) = line {
        limit(|now, l| l.line(now, &line));
    }
}

/// Prints the counts of FFmpeg's lines held back so far (at the end of a file).
pub fn flush_log() {
    limit(|now, l| l.flush(now));
}

/// The constants, once [`init`] succeeded.
/// [`init`] for a part that may come first (a file's probe): FFmpeg made ready, its log
/// level `warning`, unless it is already (the player's call sets its own).
pub fn ready() -> Result<Consts, String> {
    match CONSTS.get() {
        Some(Ok(c)) => Ok(*c),
        Some(Err(e)) => Err(e.clone()),
        None => init("warning"),
    }
}

pub fn consts() -> Consts {
    match CONSTS.get() {
        Some(Ok(c)) => *c,
        _ => Consts::default(),
    }
}

/// A codec id by name ("h264"); 0 (none) for a name FFmpeg doesn't know.
pub fn codec_id(name: &str) -> c_int {
    let Ok(name) = CString::new(name) else {
        return 0;
    };
    // SAFETY: `name` is a NUL-terminated string that outlives the call; the shim only looks
    // it up in FFmpeg's static descriptor table.
    unsafe { tern_ff_codec_id(name.as_ptr()) }
}

/// The software decoder for a codec id, if this FFmpeg has one: its name and threading
/// (1 frame threads, 2 slice threads, 4 its own).
pub fn soft_decoder(codec_id: c_int) -> Option<(String, i32)> {
    // SAFETY: walks FFmpeg's static codec tables; the result is a static codec or null.
    let c = unsafe { tern_ff_soft_decoder(codec_id) };
    if c.is_null() {
        return None;
    }
    // SAFETY: `c` is a static codec; its name is a static string.
    let name = cstr_or(unsafe { tern_ff_codec_name(c) }, "?");
    // SAFETY: as above.
    Some((name, unsafe { tern_ff_codec_threads(c) }))
}

/// A pixel format sorted for src/soft.rs; `None` for an unknown format.
pub fn pix_kind(fmt: c_int) -> Option<PixInfo> {
    let mut p = PixInfo::default();
    // SAFETY: looks up FFmpeg's static pixel format table; the shim writes `p` only.
    (unsafe { tern_ff_pix_kind(fmt, &mut p) } == 0).then_some(p)
}

/// Whether libavfilter has `bwdif`.
pub fn has_bwdif() -> bool {
    // SAFETY: looks up libavfilter's static filter table.
    unsafe { tern_ff_has_bwdif() != 0 }
}

/// libswscale's version ("9.1.100").
pub fn swscale_release() -> String {
    // SAFETY: returns a constant; no arguments, no state.
    let v = unsafe { swscale_version() };
    format!("{}.{}.{}", v >> 16, (v >> 8) & 0xff, v & 0xff)
}

/// Whether the HEVC decoder has a hardware path for DRM device contexts (the V4L2 request
/// hwaccel): -1 without an HEVC decoder.
pub fn hevc_drm_hwaccel() -> i32 {
    // SAFETY: walks FFmpeg's static codec tables.
    unsafe { tern_ff_hevc_drm_hwaccel() }
}

fn mastering_from(m: &RawMastering) -> Option<MasteringDisplay> {
    if m.has_primaries == 0 && m.has_luminance == 0 {
        return None;
    }
    let r = |v: [c_int; 2]| Rational::new(v[0], v[1]);
    Some(MasteringDisplay {
        primaries: [
            [r(m.prim[0][0]), r(m.prim[0][1])],
            [r(m.prim[1][0]), r(m.prim[1][1])],
            [r(m.prim[2][0]), r(m.prim[2][1])],
        ],
        white_point: [r(m.white[0]), r(m.white[1])],
        min_luminance: r(m.min_lum),
        max_luminance: r(m.max_lum),
        has_primaries: m.has_primaries != 0,
        has_luminance: m.has_luminance != 0,
    })
}

/// Codec parameters copied out of a stream: owned, read-only, shareable between threads.
pub struct Params {
    ptr: *mut AVCodecParameters,
    pub info: StreamInfo,
}

// SAFETY: the parameters are a private copy, never written after `Input::params` made them,
// and FFmpeg only reads them (decoder setup, muxer stream).
unsafe impl Send for Params {}
// SAFETY: as above: shared reads only.
unsafe impl Sync for Params {}

impl Params {
    /// The parameters of a subtitle stream Tern demuxes itself (VobSub beside the film): its
    /// codec by FFmpeg's name and its extradata, its times in microseconds.
    pub fn subtitle(codec: &str, extradata: &[u8]) -> Result<Params, FfError> {
        let id = codec_id(codec);
        let size = c_int::try_from(extradata.len()).map_err(|_| err("extradata", -22))?;
        // SAFETY: allocates fresh parameters (null on failure).
        let ptr = unsafe { avcodec_parameters_alloc() };
        if ptr.is_null() {
            return Err(err("avcodec_parameters_alloc", -12));
        }
        let p = Params {
            ptr,
            info: StreamInfo {
                codec_type: consts().media_subtitle,
                codec_id: id,
                tb_num: 1,
                tb_den: 1_000_000,
                ..StreamInfo::default()
            },
        };
        // SAFETY: `ptr` is fresh and ours; the shim copies `size` bytes of `extradata`,
        // which outlives the call.
        let r = unsafe { tern_ff_par_subtitle(p.ptr, id, extradata.as_ptr(), size) };
        check("the subtitle's parameters", r)?;
        Ok(p)
    }

    pub fn mastering(&self) -> Option<MasteringDisplay> {
        let mut m = RawMastering::default();
        // SAFETY: `ptr` is valid while self lives; the shim writes `m` only.
        (unsafe { tern_ff_par_mastering(self.ptr, &mut m) } == 1)
            .then(|| mastering_from(&m))
            .flatten()
    }

    pub fn content_light(&self) -> Option<ContentLight> {
        let (mut cll, mut fall) = (0, 0);
        // SAFETY: as above.
        (unsafe { tern_ff_par_cll(self.ptr, &mut cll, &mut fall) } == 1).then_some(ContentLight {
            max_cll: cll,
            max_fall: fall,
        })
    }

    /// Dolby Vision: profile × 100 + base-layer compatibility id.
    pub fn dovi(&self) -> Option<u32> {
        // SAFETY: as above.
        let v = unsafe { tern_ff_par_dovi(self.ptr) };
        (v >= 0).then_some(v as u32)
    }

    /// Dolby Vision's level, when the configuration record gives one.
    pub fn dovi_level(&self) -> Option<u8> {
        // SAFETY: as above.
        let v = unsafe { tern_ff_par_dovi_level(self.ptr) };
        u8::try_from(v).ok().filter(|l| *l > 0)
    }
}

impl Drop for Params {
    fn drop(&mut self) {
        // SAFETY: allocated by avcodec_parameters_alloc, freed once.
        unsafe { avcodec_parameters_free(&mut self.ptr) };
    }
}

/// Tern's demuxers ([`formats::DEMUXERS`]) as the shim takes them.
fn demuxer_list() -> Result<CString, FfError> {
    CString::new(formats::whitelist()).map_err(|_| err("a NUL in the format list", -22))
}

/// An open input file. FFmpeg reads it through a read-only descriptor and opens nothing
/// itself (csrc/ffshim.c, `tern_ff_open_input_fd`); only the demuxers on Tern's list
/// ([`formats`]) open.
pub struct Input {
    ctx: *mut AVFormatContext,
    /// The custom I/O on the descriptor (or over memory), closed after `ctx`.
    pb: *mut AVIOContext,
    /// `pb` reads memory ([`Input::open_memory`]).
    mem: bool,
}

// SAFETY: a format context is not tied to a thread; `Input` is used by one thread at a time
// (`&mut self` for everything that touches it).
unsafe impl Send for Input {}

impl Input {
    /// Opens `path` read-only ([`MediaFile`], the program's only way to open media) and the
    /// demuxer on its descriptor; the path itself goes to FFmpeg only as a name to probe by.
    pub fn open(path: &Path) -> Result<Input, FfError> {
        let c = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| err("the path has a NUL byte", -22))?;
        let file = MediaFile::open(path).map_err(|e| {
            err(
                format!("open: {e}"),
                -e.raw_os_error().filter(|&n| n > 0).unwrap_or(libc::EINVAL),
            )
        })?;
        let list = demuxer_list()?;
        let (mut ctx, mut pb) = (ptr::null_mut(), ptr::null_mut());
        let mut refused = [0 as c_char; 64];
        // SAFETY: `ctx` and `pb` are null pointers to fill; the descriptor is open for the
        // call (FFmpeg keeps a dup of it, not this one); the name and the list are
        // NUL-terminated; `refused` is writable for the length given, which the shim
        // NUL-terminates within. On failure the shim frees what it allocated and leaves
        // both null.
        let r = unsafe {
            tern_ff_open_input_fd(
                &mut ctx,
                &mut pb,
                file.as_raw_fd(),
                c.as_ptr(),
                list.as_ptr(),
                refused.as_mut_ptr(),
                refused.len() as c_int,
            )
        };
        drop(file);
        if r < 0 && refused[0] != 0 {
            // SAFETY: the shim wrote a NUL-terminated name within the buffer.
            let name = unsafe { CStr::from_ptr(refused.as_ptr()) }.to_string_lossy();
            return Err(err(formats::refusal(&name), r));
        }
        check("avformat_open_input", r)?;
        let input = Input {
            ctx,
            pb,
            mem: false,
        };
        // SAFETY: `ctx` is open.
        check("avformat_find_stream_info", unsafe {
            avformat_find_stream_info(input.ctx, ptr::null_mut())
        })?;
        Ok(input)
    }

    /// Opens `data` (copied) as a file named `name`, demuxed by FFmpeg's demuxer `format`
    /// (no probe): a subtitle file beside the media, read whole through [`MediaFile`] and
    /// decoded to UTF-8 by the caller.
    pub fn open_memory(name: &str, format: &str, data: &[u8]) -> Result<Input, FfError> {
        let c = CString::new(name.replace('\0', "")).map_err(|_| err("a NUL in the name", -22))?;
        let f = CString::new(format).map_err(|_| err("a NUL in the format", -22))?;
        if !formats::allowed(format) {
            return Err(err(formats::refusal(format), DEMUXER_NOT_FOUND));
        }
        let list = demuxer_list()?;
        let (mut ctx, mut pb) = (ptr::null_mut(), ptr::null_mut());
        // SAFETY: `ctx` and `pb` are null pointers to fill; `data` is valid for its length,
        // which the shim copies (it refuses more than 64 MB); the name, format and list are
        // NUL-terminated. On failure the shim frees what it allocated and leaves both null.
        check("avformat_open_input", unsafe {
            tern_ff_open_input_mem(
                &mut ctx,
                &mut pb,
                data.as_ptr(),
                data.len() as i64,
                c.as_ptr(),
                f.as_ptr(),
                list.as_ptr(),
            )
        })?;
        let input = Input { ctx, pb, mem: true };
        // SAFETY: `ctx` is open.
        check("avformat_find_stream_info", unsafe {
            avformat_find_stream_info(input.ctx, ptr::null_mut())
        })?;
        Ok(input)
    }

    /// Stream `index` when it is an attachment with data: its bytes, file name and MIME type
    /// (empty when the file gives none), borrowed from the open file.
    pub fn attachment(&self, index: usize) -> Option<(&[u8], String, String)> {
        let (mut data, mut size, mut name, mut mime) = (ptr::null(), 0, ptr::null(), ptr::null());
        // SAFETY: `ctx` is open; the shim checks the index and writes the four outputs only.
        let r = unsafe {
            tern_ff_attachment(
                self.ctx,
                index as c_int,
                &mut data,
                &mut size,
                &mut name,
                &mut mime,
            )
        };
        if r != 0 || data.is_null() || size <= 0 {
            return None;
        }
        // SAFETY: the stream's extradata is `size` bytes, owned by the context, alive while
        // `self` is (the borrow ties the slice to it); nothing frees it before the context.
        let bytes = unsafe { std::slice::from_raw_parts(data, size as usize) };
        Some((bytes, tag_text(name), cstr_or(mime, "")))
    }

    pub fn format_name(&self) -> String {
        // SAFETY: `ctx` is open; the name is static.
        cstr_or(unsafe { tern_ff_fmt_name(self.ctx) }, "")
    }

    /// The file's duration and start time in microseconds (`AV_TIME_BASE`), `nopts` if unknown.
    pub fn duration_start(&self) -> (i64, i64) {
        // SAFETY: `ctx` is open.
        unsafe {
            (
                tern_ff_fmt_duration(self.ctx),
                tern_ff_fmt_start_time(self.ctx),
            )
        }
    }

    pub fn streams(&self) -> Vec<StreamInfo> {
        // SAFETY: `ctx` is open.
        let n = unsafe { tern_ff_fmt_nb_streams(self.ctx) };
        (0..n)
            .filter_map(|i| {
                let mut s = StreamInfo::default();
                // SAFETY: `i` is in range; the shim writes `s` only.
                (unsafe { tern_ff_stream_info(self.ctx, i, &mut s) } == 0).then_some(s)
            })
            .collect()
    }

    /// FFmpeg's pick for the best stream of a media type, or `None`.
    pub fn best_stream(&self, media: c_int) -> Option<usize> {
        // SAFETY: `ctx` is open; no decoder is asked for.
        let r = unsafe { av_find_best_stream(self.ctx, media, -1, -1, ptr::null_mut(), 0) };
        (r >= 0).then_some(r as usize)
    }

    pub fn params(&self, index: usize) -> Option<Params> {
        let info = self
            .streams()
            .into_iter()
            .find(|s| s.index as usize == index)?;
        // SAFETY: `ctx` is open, `index` checked against its streams.
        let src = unsafe { tern_ff_stream_codecpar(self.ctx, index as c_int) };
        if src.is_null() {
            return None;
        }
        // SAFETY: allocates fresh parameters (null on failure).
        let dst = unsafe { avcodec_parameters_alloc() };
        if dst.is_null() {
            return None;
        }
        let p = Params { ptr: dst, info };
        // SAFETY: both are valid parameters; dst is ours.
        (unsafe { avcodec_parameters_copy(dst, src) } >= 0).then_some(p)
    }

    /// A stream's metadata tag ("language", "title"), cleaned and cut (`tern_core::tag`);
    /// `None` when absent or empty.
    pub fn stream_tag(&self, index: usize, key: &CStr) -> Option<String> {
        // SAFETY: `ctx` is open; the shim checks the index; the key is NUL-terminated.
        let p = unsafe { tern_ff_stream_tag(self.ctx, index as c_int, key.as_ptr()) };
        let v = tag_text(p);
        (!v.is_empty()).then_some(v)
    }

    /// The chapters: start in microseconds of file time, and title (empty when none). At
    /// most `chapters::MAX_CHAPTERS`, the titles cleaned and cut (`tern_core::tag`).
    pub fn chapters(&self) -> Vec<(i64, String)> {
        // SAFETY: `ctx` is open.
        let n = unsafe { tern_ff_fmt_nb_chapters(self.ctx) };
        let n = n.clamp(0, chapters::MAX_CHAPTERS as c_int);
        (0..n)
            .filter_map(|i| {
                let (mut start, mut title) = (0i64, ptr::null());
                // SAFETY: `i` is in range (the shim checks it again); it writes both outputs.
                let r = unsafe { tern_ff_chapter(self.ctx, i, &mut start, &mut title) };
                // the title, when there is one, is the context's string: copied at once
                (r == 0).then(|| (start, tag_text(title)))
            })
            .collect()
    }

    /// Whether the demuxer reads a stream at all (others are skipped cheaply).
    pub fn set_discard(&mut self, index: usize, discard: bool) {
        let c = consts();
        // SAFETY: `ctx` is open; the shim checks the index.
        unsafe {
            tern_ff_stream_set_discard(
                self.ctx,
                index as c_int,
                if discard {
                    c.discard_all
                } else {
                    c.discard_default
                },
            )
        };
    }

    /// The next packet, `None` at the end of the file.
    pub fn read(&mut self) -> Result<Option<Packet>, FfError> {
        let pkt = Packet::new()?;
        // SAFETY: `ctx` is open, `pkt` an allocated empty packet.
        let r = unsafe { av_read_frame(self.ctx, pkt.ptr) };
        if r == consts().averror_eof {
            return Ok(None);
        }
        check("av_read_frame", r)?;
        Ok(Some(pkt))
    }

    /// Seeks to the last key frame at or before `ts_us` (microseconds, file time).
    pub fn seek(&mut self, ts_us: i64) -> Result<(), FfError> {
        // SAFETY: `ctx` is open; stream -1 means AV_TIME_BASE units.
        let r = unsafe { avformat_seek_file(self.ctx, -1, i64::MIN, ts_us, ts_us, 0) };
        if r >= 0 {
            return Ok(());
        }
        // SAFETY: as above; a looser seek for formats without an index before ts.
        check("avformat_seek_file", unsafe {
            avformat_seek_file(self.ctx, -1, i64::MIN, ts_us, i64::MAX, 0)
        })
        .map(|_| ())
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        // SAFETY: opened by the shim; the context doesn't own `pb` (custom I/O), so it is
        // closed first, then `pb` (and with it FFmpeg's dup of the descriptor, or the copy of
        // the memory), by the function that matches how it was made. Each once.
        unsafe {
            avformat_close_input(&mut self.ctx);
            if self.mem {
                tern_ff_avio_mem_close(&mut self.pb);
            } else {
                tern_ff_avio_close(&mut self.pb);
            }
        }
        // the file's FFmpeg lines held back, counted, before the next file's
        flush_log();
    }
}

/// A demuxed packet.
pub struct Packet {
    ptr: *mut AVPacket,
}

// SAFETY: a packet's data is reference-counted and not tied to a thread; one owner at a time.
unsafe impl Send for Packet {}

impl Packet {
    fn new() -> Result<Packet, FfError> {
        // SAFETY: allocates an empty packet (null on failure).
        let ptr = unsafe { av_packet_alloc() };
        if ptr.is_null() {
            Err(err("av_packet_alloc", -12))
        } else {
            Ok(Packet { ptr })
        }
    }

    /// A packet with a copy of `data`, at `pts`, of stream 0.
    pub fn with_data(data: &[u8], pts: i64) -> Result<Packet, FfError> {
        let size = c_int::try_from(data.len()).map_err(|_| err("a packet", -22))?;
        let p = Packet::new()?;
        // SAFETY: `ptr` is a fresh, empty packet of ours; the shim copies `size` bytes of
        // `data`, which outlives the call, into a buffer the packet then owns.
        let r = unsafe { tern_ff_packet_fill(p.ptr, data.as_ptr(), size, pts) };
        check("av_new_packet", r)?;
        Ok(p)
    }

    pub fn info(&self) -> PacketInfo {
        let mut i = PacketInfo::default();
        // SAFETY: `ptr` is a valid packet; the shim writes `i` only.
        unsafe { tern_ff_packet_info(self.ptr, &mut i) };
        i
    }

    /// The packet's bytes (borrowed: valid while the packet is).
    pub fn data(&self) -> &[u8] {
        let mut n: c_int = 0;
        // SAFETY: `ptr` is a valid packet; the shim writes `n` and returns its data pointer
        // (null when `n` is 0).
        let p = unsafe { tern_ff_packet_data(self.ptr, &mut n) };
        if p.is_null() || n <= 0 {
            return &[];
        }
        // SAFETY: FFmpeg's packet owns `n` bytes at `p` (a reference-counted buffer) for as
        // long as the packet is neither changed nor freed; the slice borrows `self`, which
        // only `&mut self` or a drop could change or free.
        unsafe { std::slice::from_raw_parts(p, n as usize) }
    }

    /// Whether the container gave HDR10+ metadata with the packet.
    pub fn has_hdr10_plus(&self) -> bool {
        // SAFETY: `ptr` is a valid packet; the shim only reads its side data.
        unsafe { tern_ff_packet_hdr10plus(self.ptr) == 1 }
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        // SAFETY: allocated by av_packet_alloc; frees it and its data reference once.
        unsafe { av_packet_free(&mut self.ptr) };
    }
}

/// One rectangle of a decoded subtitle, borrowed from it.
pub enum SubRect<'a> {
    /// 8-bit indices (`linesize` bytes a row) into a palette of straight-alpha ARGB.
    Bitmap {
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        indices: &'a [u8],
        linesize: usize,
        palette: &'a [u32],
        forced: bool,
    },
    /// An ASS event (a Dialogue line without its timing).
    Ass(String),
}

/// A subtitle decoder and the subtitle it last decoded.
pub struct SubDecoder {
    dec: Decoder,
    sub: *mut AVSubtitle,
    info: SubInfo,
}

// SAFETY: the context and the AVSubtitle belong to this value alone; FFmpeg keeps no
// thread-local state for them.
unsafe impl Send for SubDecoder {}

impl SubDecoder {
    /// Opens the stream's decoder with its time base as `pkt_timebase` (so a subtitle's pts
    /// is in microseconds and a missing end comes from the packet's duration, decode.c).
    pub fn open(par: &Params) -> Result<SubDecoder, FfError> {
        let (dec, _) = Decoder::open_audio(par, &[])?;
        // SAFETY: allocates an empty AVSubtitle (null on failure).
        let sub = unsafe { tern_ff_sub_alloc() };
        if sub.is_null() {
            return Err(err("av_mallocz", -12));
        }
        Ok(SubDecoder {
            dec,
            sub,
            info: SubInfo::default(),
        })
    }

    /// Decodes a packet; `Some` with what it completed (its rectangles: [`SubDecoder::rects`]).
    pub fn decode(&mut self, pkt: &Packet) -> Result<Option<SubInfo>, FfError> {
        let mut got: c_int = 0;
        // SAFETY: the context is open, `sub` is ours (its old content is freed by the shim
        // first), the packet is valid; the shim writes `info` only.
        let r = unsafe {
            tern_ff_sub_decode(self.dec.ctx, self.sub, pkt.ptr, &mut got, &mut self.info)
        };
        check("avcodec_decode_subtitle2", r)?;
        Ok((got != 0).then_some(self.info))
    }

    /// The last decoded subtitle's rectangles, borrowed until the next decode.
    pub fn rects(&self) -> Vec<SubRect<'_>> {
        let mut out = Vec::new();
        for i in 0..self.info.num_rects.clamp(0, 64) {
            let mut r = RawSubRect::default();
            // SAFETY: `sub` holds the last decoded subtitle; the shim checks `i` and writes
            // `r` only.
            if unsafe { tern_ff_sub_rect(self.sub, i, &mut r) } != 0 {
                continue;
            }
            match r.kind {
                1 if !r.data.is_null() && r.w > 0 && r.h > 0 && r.linesize >= r.w => {
                    let (rows, ls) = (r.h as usize, r.linesize as usize);
                    // the last row needs only its `w` bytes (no decoder has to pad it)
                    let len = (rows - 1) * ls + r.w as usize;
                    // SAFETY: FFmpeg's bitmap holds `h` rows `linesize` bytes apart, the last
                    // at least `w` long, alive while `sub` holds it (until the next decode,
                    // which needs `&mut self`).
                    let indices = unsafe { std::slice::from_raw_parts(r.data, len) };
                    let colours = if r.palette.is_null() {
                        0
                    } else {
                        r.nb_colors.clamp(0, 256) as usize
                    };
                    // SAFETY: `data[1]` is the palette, `nb_colors` (at most 256) 32-bit
                    // entries in an AVPALETTE_SIZE (1024-byte) allocation from av_malloc,
                    // aligned for u32, alive as the bitmap.
                    let palette: &[u32] = if colours == 0 {
                        &[]
                    } else {
                        unsafe { std::slice::from_raw_parts(r.palette, colours) }
                    };
                    out.push(SubRect::Bitmap {
                        x: r.x,
                        y: r.y,
                        w: r.w as u32,
                        h: r.h as u32,
                        indices,
                        linesize: ls,
                        palette,
                        forced: r.flags & 1 != 0,
                    });
                }
                3 if !r.ass.is_null() => out.push(SubRect::Ass(cstr_or(r.ass, ""))),
                _ => {}
            }
        }
        out
    }

    /// The ASS header of a text stream; empty for bitmaps.
    pub fn header(&self) -> String {
        let mut size: c_int = 0;
        // SAFETY: reads the open context's header pointer and size.
        let p = unsafe { tern_ff_sub_header(self.dec.ctx, &mut size) };
        if p.is_null() || size <= 0 {
            return String::new();
        }
        // SAFETY: the decoder's header is `size` bytes, alive with the context; copied now.
        let bytes = unsafe { std::slice::from_raw_parts(p, size.min(1 << 20) as usize) };
        String::from_utf8_lossy(bytes)
            .trim_end_matches('\0')
            .to_string()
    }

    pub fn flush(&mut self) {
        self.dec.flush();
    }
}

impl Drop for SubDecoder {
    fn drop(&mut self) {
        // SAFETY: allocated by the shim; frees its rectangles and itself once.
        unsafe { tern_ff_sub_free(&mut self.sub) };
    }
}

/// The DRM hardware device context the V4L2 request hwaccel needs (as a format filter).
pub struct HwDevice {
    ptr: *mut AVBufferRef,
}

// SAFETY: an AVBufferRef to a device context; FFmpeg's buffer references are thread-safe and
// the context is only read after creation.
unsafe impl Send for HwDevice {}
// SAFETY: as above.
unsafe impl Sync for HwDevice {}

impl HwDevice {
    /// `path`: a DRM node, or `None` (FFmpeg then uses fd -1, enough for the format filter).
    pub fn drm(path: Option<&str>) -> Result<HwDevice, FfError> {
        let name = match path {
            Some(p) => {
                Some(CString::new(p).map_err(|_| err("the device path has a NUL byte", -22))?)
            }
            None => None,
        };
        let mut ptr = ptr::null_mut();
        // SAFETY: `ptr` is filled on success; the name is NUL-terminated or null.
        check("av_hwdevice_ctx_create(DRM)", unsafe {
            av_hwdevice_ctx_create(
                &mut ptr,
                consts().hwdevice_drm,
                name.as_ref().map_or(ptr::null(), |n| n.as_ptr()),
                ptr::null_mut(),
                0,
            )
        })?;
        Ok(HwDevice { ptr })
    }
}

impl Drop for HwDevice {
    fn drop(&mut self) {
        // SAFETY: our reference, dropped once.
        unsafe { av_buffer_unref(&mut self.ptr) };
    }
}

/// What a receive gave.
pub enum Received {
    Frame(Frame),
    Again,
    Eof,
}

/// An open video decoder.
pub struct Decoder {
    ctx: *mut AVCodecContext,
}

// SAFETY: a codec context is used by one thread at a time (`&mut self`); FFmpeg's own decode
// threads are internal to it.
unsafe impl Send for Decoder {}

impl Decoder {
    pub fn open(
        par: &Params,
        hw: Option<&HwDevice>,
        threads: u32,
        extra_hw_frames: u32,
    ) -> Result<Decoder, FfError> {
        // SAFETY: looks up a static codec.
        let codec = unsafe { avcodec_find_decoder(par.info.codec_id) };
        if codec.is_null() {
            return Err(err(
                format!("no decoder for {}", codec_name(par.info.codec_id)),
                -38,
            ));
        }
        // SAFETY: allocates a context for `codec` (null on failure).
        let ctx = unsafe { avcodec_alloc_context3(codec) };
        if ctx.is_null() {
            return Err(err("avcodec_alloc_context3", -12));
        }
        let d = Decoder { ctx };
        // SAFETY: both are valid; copies the stream's parameters into the context.
        check("avcodec_parameters_to_context", unsafe {
            avcodec_parameters_to_context(d.ctx, par.ptr)
        })?;
        // SAFETY: the context is valid and not yet open; the hw reference is taken by the shim.
        check("decoder setup", unsafe {
            tern_ff_decoder_setup(
                d.ctx,
                hw.map_or(ptr::null_mut(), |h| h.ptr),
                threads.min(16) as c_int,
                extra_hw_frames.min(64) as c_int,
                par.info.tb_num,
                par.info.tb_den,
            )
        })?;
        // SAFETY: opens the context with its own codec; no options.
        check("avcodec_open2", unsafe {
            avcodec_open2(d.ctx, codec, ptr::null_mut())
        })?;
        Ok(d)
    }

    /// A software decoder for the stream ([`soft_decoder`]'s choice) with `threads` of frame
    /// and slice threading; returns the decoder's name too.
    pub fn open_soft(par: &Params, threads: u32) -> Result<(Decoder, String), FfError> {
        // SAFETY: walks FFmpeg's static codec tables; the result is a static codec or null.
        let codec = unsafe { tern_ff_soft_decoder(par.info.codec_id) };
        if codec.is_null() {
            return Err(err(
                format!("no software decoder for {}", codec_name(par.info.codec_id)),
                -38,
            ));
        }
        // SAFETY: a static codec's static name.
        let name = cstr_or(unsafe { tern_ff_codec_name(codec) }, "?");
        // SAFETY: allocates a context for `codec` (null on failure).
        let ctx = unsafe { avcodec_alloc_context3(codec) };
        if ctx.is_null() {
            return Err(err("avcodec_alloc_context3", -12));
        }
        let d = Decoder { ctx };
        // SAFETY: both are valid; copies the stream's parameters into the context.
        check("avcodec_parameters_to_context", unsafe {
            avcodec_parameters_to_context(d.ctx, par.ptr)
        })?;
        // SAFETY: the context is valid and not yet open; plain fields are set.
        check("software decoder setup", unsafe {
            tern_ff_soft_decoder_setup(
                d.ctx,
                threads.clamp(1, 16) as c_int,
                par.info.tb_num,
                par.info.tb_den,
            )
        })?;
        // SAFETY: opens the context with its own codec; no options.
        check("avcodec_open2", unsafe {
            avcodec_open2(d.ctx, codec, ptr::null_mut())
        })?;
        Ok((d, name))
    }

    /// The threads an open decoder uses ("4 frame threads", "1 thread", as it shows).
    pub fn threading(&self) -> Threads {
        let (mut count, mut kind) = (0, 0);
        // SAFETY: the context is valid; the shim reads two of its fields into ours.
        unsafe { tern_ff_decoder_threading(self.ctx, &mut count, &mut kind) };
        Threads {
            count: u32::try_from(count).unwrap_or(0).max(1),
            kind: match kind {
                1 => Threading::Frame,
                2 => Threading::Slice,
                _ => Threading::Unknown,
            },
        }
    }

    /// The catch-up levers: 0 everything decoded, 1 no loop filter on non-reference frames,
    /// 2 those frames skipped, 3 key frames only.
    pub fn catch_up(&mut self, level: i32) {
        // SAFETY: the context is open; two plain fields the decoder reads per frame.
        unsafe { tern_ff_decoder_catch_up(self.ctx, level.clamp(0, 3)) };
    }

    /// An audio decoder for the stream: FFmpeg's own for its codec, the stream's time base for
    /// its packets, one thread, and `options` (the decoder's AVOptions). An option the decoder
    /// doesn't know is returned by name, for the log.
    pub fn open_audio(
        par: &Params,
        options: &[(&str, &str)],
    ) -> Result<(Decoder, Vec<String>), FfError> {
        // SAFETY: looks up a static codec.
        let codec = unsafe { avcodec_find_decoder(par.info.codec_id) };
        if codec.is_null() {
            return Err(err(
                format!("no decoder for {}", codec_name(par.info.codec_id)),
                -38,
            ));
        }
        // SAFETY: allocates a context for `codec` (null on failure).
        let ctx = unsafe { avcodec_alloc_context3(codec) };
        if ctx.is_null() {
            return Err(err("avcodec_alloc_context3", -12));
        }
        let d = Decoder { ctx };
        // SAFETY: both are valid; copies the stream's parameters into the context.
        check("avcodec_parameters_to_context", unsafe {
            avcodec_parameters_to_context(d.ctx, par.ptr)
        })?;
        // SAFETY: the context is valid and not yet open; plain fields are set.
        check("audio decoder setup", unsafe {
            tern_ff_audio_decoder_setup(d.ctx, par.info.tb_num, par.info.tb_den)
        })?;
        let mut opts: *mut AVDictionary = ptr::null_mut();
        for (k, v) in options {
            let (Ok(k), Ok(v)) = (CString::new(*k), CString::new(*v)) else {
                continue;
            };
            // SAFETY: both strings are NUL-terminated and copied by FFmpeg; `opts` is null or
            // a dictionary FFmpeg made.
            unsafe { av_dict_set(&mut opts, k.as_ptr(), v.as_ptr(), 0) };
        }
        // SAFETY: opens the context with its own codec; FFmpeg takes the options it knows out
        // of `opts` and leaves the rest.
        let r = unsafe { avcodec_open2(d.ctx, codec, &mut opts) };
        let mut unknown = Vec::new();
        for i in 0..64 {
            // SAFETY: reads the (possibly null) dictionary; the key lives until it is freed,
            // and is copied at once.
            let k = unsafe { tern_ff_dict_key(opts, i) };
            if k.is_null() {
                break;
            }
            unknown.push(cstr_or(k, "?"));
        }
        // SAFETY: frees what is left of the dictionary (null is fine).
        unsafe { av_dict_free(&mut opts) };
        check("avcodec_open2", r)?;
        Ok((d, unknown))
    }

    /// The output format as negotiated: (pix_fmt, sw_pix_fmt) names.
    pub fn formats(&self) -> (String, String) {
        // SAFETY: the context is open.
        unsafe {
            (
                pix_fmt_name(tern_ff_decoder_pix_fmt(self.ctx)),
                pix_fmt_name(tern_ff_decoder_sw_pix_fmt(self.ctx)),
            )
        }
    }

    /// Sends a packet (`None` drains). `Ok(false)` when the decoder wants frames taken first.
    pub fn send(&mut self, pkt: Option<&Packet>) -> Result<bool, FfError> {
        // SAFETY: the context is open; the packet is valid or null (drain); FFmpeg refs it.
        let r = unsafe { avcodec_send_packet(self.ctx, pkt.map_or(ptr::null(), |p| p.ptr)) };
        let c = consts();
        if r == c.averror_eagain {
            Ok(false)
        } else if r == c.averror_eof {
            Ok(true)
        } else {
            check("avcodec_send_packet", r).map(|_| true)
        }
    }

    pub fn receive(&mut self) -> Result<Received, FfError> {
        // SAFETY: allocates an empty frame (null on failure).
        let f = unsafe { av_frame_alloc() };
        if f.is_null() {
            return Err(err("av_frame_alloc", -12));
        }
        let frame = Frame { ptr: f };
        // SAFETY: the context is open; `f` is an empty frame it fills.
        let r = unsafe { avcodec_receive_frame(self.ctx, frame.ptr) };
        let c = consts();
        if r == c.averror_eagain {
            Ok(Received::Again)
        } else if r == c.averror_eof {
            Ok(Received::Eof)
        } else {
            check("avcodec_receive_frame", r)?;
            Ok(Received::Frame(frame))
        }
    }

    pub fn flush(&mut self) {
        // SAFETY: the context is open.
        unsafe { avcodec_flush_buffers(self.ctx) };
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: allocated by avcodec_alloc_context3; closes and frees once. Frames already
        // received keep their buffers (reference-counted).
        unsafe { avcodec_free_context(&mut self.ctx) };
    }
}

/// A decoded frame: its buffers stay the decoder's until this is dropped.
pub struct Frame {
    ptr: *mut AVFrame,
}

// SAFETY: a frame's buffers are reference-counted; the frame has one owner at a time and is
// only read after decoding.
unsafe impl Send for Frame {}

impl Frame {
    pub fn info(&self) -> FrameInfo {
        let mut i = FrameInfo::default();
        // SAFETY: a valid frame; the shim writes `i` only.
        unsafe { tern_ff_frame_info(self.ptr, &mut i) };
        i
    }

    /// What a resampler needs to know of a decoded audio frame (a video frame has no
    /// channels, so no resampler takes it).
    pub fn audio_kind(&self) -> FrameKind {
        let a = self.audio();
        FrameKind {
            channels: a.nb_channels,
            layout: a.layout(),
            format: a.format,
            rate: a.sample_rate,
        }
    }

    /// A decoded audio frame's timing, format and channels.
    pub fn audio(&self) -> AudioInfo {
        let mut i = AudioInfo::default();
        // SAFETY: a valid frame; the shim writes `i` only.
        unsafe { tern_ff_audio_info(self.ptr, &mut i) };
        i
    }

    /// The frame's pixel format sorted, `None` for an unknown one.
    pub fn pix(&self) -> Option<PixInfo> {
        pix_kind(self.info().format)
    }

    /// A software frame's planes, borrowed from it; `None` for a hardware frame, or one
    /// FFmpeg's tables don't describe.
    pub fn planes(&self) -> Option<Vec<SrcPlane<'_>>> {
        let mut p = RawPlanes::default();
        // SAFETY: a valid frame; the shim writes `p` only.
        if unsafe { tern_ff_frame_planes(self.ptr, &mut p) } != 0 {
            return None;
        }
        let n = p.nb_planes.clamp(0, 4) as usize;
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let (Ok(stride), Ok(rows), Ok(bytes)) = (
                usize::try_from(p.linesize[i]),
                usize::try_from(p.rows[i]),
                usize::try_from(p.row_bytes[i]),
            ) else {
                return None;
            };
            if p.data[i].is_null() || rows == 0 || bytes == 0 || stride < bytes {
                return None;
            }
            let len = (rows - 1).checked_mul(stride)?.checked_add(bytes)?;
            // SAFETY: FFmpeg's plane `i` holds `rows` rows of `bytes` bytes, `stride` apart,
            // from `data[i]` (the shim read the three from the frame and the format's table,
            // and checked the stride is no narrower than a row); the frame owns that memory
            // (reference-counted buffers nobody writes once decoded) for as long as `self`
            // is borrowed, which the slice's lifetime ties it to.
            let data = unsafe { std::slice::from_raw_parts(p.data[i], len) };
            out.push(SrcPlane { data, stride });
        }
        Some(out)
    }

    /// Layer 0 of the DRM PRIME descriptor; `None` when the frame isn't DRM PRIME.
    pub fn drm(&self) -> Option<DrmInfo> {
        let mut d = DrmInfo::default();
        // SAFETY: as above.
        (unsafe { tern_ff_frame_drm(self.ptr, &mut d) } == 0).then_some(d)
    }

    pub fn mastering(&self) -> Option<MasteringDisplay> {
        let mut m = RawMastering::default();
        // SAFETY: as above.
        (unsafe { tern_ff_frame_mastering(self.ptr, &mut m) } == 1)
            .then(|| mastering_from(&m))
            .flatten()
    }

    pub fn content_light(&self) -> Option<ContentLight> {
        let (mut cll, mut fall) = (0, 0);
        // SAFETY: as above.
        (unsafe { tern_ff_frame_cll(self.ptr, &mut cll, &mut fall) } == 1).then_some(ContentLight {
            max_cll: cll,
            max_fall: fall,
        })
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: allocated by av_frame_alloc; unrefs its buffers and frees it once.
        unsafe { av_frame_free(&mut self.ptr) };
    }
}

/// libswscale from a decoder's format to `yuv420p` or `yuv420p10le`, same size, written
/// straight into a scanout buffer.
pub struct Scaler {
    ptr: *mut SwsContext,
    format: c_int,
    width: c_int,
    height: c_int,
    /// What the context writes: the only layout `convert` writes into.
    target: soft::Target,
}

// SAFETY: a scaling context is used by one thread at a time (`&mut self`).
unsafe impl Send for Scaler {}

impl Scaler {
    pub fn new(
        format: c_int,
        width: u32,
        height: u32,
        target: soft::Target,
    ) -> Result<Scaler, FfError> {
        let (Ok(w), Ok(h)) = (c_int::try_from(width), c_int::try_from(height)) else {
            return Err(err("sws_getContext: the picture is too large", -22));
        };
        // SAFETY: plain values; the result is a new context or null.
        let ptr = unsafe { tern_ff_sws_new(format, w, h, target.code()) };
        if ptr.is_null() {
            return Err(err(
                format!("sws_getContext from {}", pix_fmt_name(format)),
                -22,
            ));
        }
        Ok(Scaler {
            ptr,
            format,
            width: w,
            height: h,
            target,
        })
    }

    /// Whether `frame` is what this context converts.
    pub fn fits(&self, info: &FrameInfo) -> bool {
        info.format == self.format && info.width == self.width && info.height == self.height
    }

    /// Converts `frame` into `dst`, a buffer of `layout`. The frame must be the format and
    /// size the context was made for, and `layout` exactly the context's target at that size
    /// (`soft::Target::takes`), held by `dst`; anything else is an error and nothing is
    /// written.
    pub fn convert(
        &mut self,
        frame: &Frame,
        layout: &Layout,
        dst: &mut [u8],
    ) -> Result<(), FfError> {
        let info = frame.info();
        if !self.fits(&info) {
            return Err(err(
                "the frame changed format or size under the scaler",
                -22,
            ));
        }
        if frame.planes().is_none() {
            return Err(err("the scaler's frame has no readable planes", -22));
        }
        let (w, h) = (self.width as u32, self.height as u32);
        if !self.target.takes(w, h, layout, dst.len()) {
            return Err(err(
                "the scaler's buffer is not its target's layout at its size",
                -22,
            ));
        }
        // SAFETY: the context was made for frames of exactly this format and size and
        // converts to `self.target` at that size (`fits`, and `new` stored both); `layout` is
        // `formats::layout(target, width, height)` itself, the layout libswscale writes for
        // that target (three planes, each `rows` rows of at most `pitch` bytes, the pitch at
        // least the target's bytes a row, offsets one after the other), and `dst` holds the
        // whole layout, slack included (`Target::takes`); `dst` is borrowed mutably for the
        // call. The frame is a software frame whose planes FFmpeg's tables describe
        // (`planes()` checked them), which libswscale reads as FFmpeg made them.
        let r = unsafe {
            tern_ff_sws_convert(
                self.ptr,
                frame.ptr,
                dst.as_mut_ptr(),
                layout.offset.as_ptr(),
                layout.pitch.as_ptr(),
            )
        };
        check("sws_scale", r).map(|_| ())
    }
}

impl Drop for Scaler {
    fn drop(&mut self) {
        // SAFETY: made by sws_getContext, freed once.
        unsafe { tern_ff_sws_free(self.ptr) };
    }
}

/// The threads a decoder uses, and how.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Threads {
    pub count: u32,
    pub kind: Threading,
}

/// "4 frame threads", "1 thread": for the log.
impl std::fmt::Display for Threads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.count, self.kind) {
            (..=1, _) => write!(f, "1 thread"),
            (n, Threading::Frame) => write!(f, "{n} frame threads"),
            (n, Threading::Slice) => write!(f, "{n} slice threads"),
            (n, Threading::Unknown) => write!(f, "{n} threads"),
        }
    }
}

/// A `bwdif` graph (send-field mode, interlaced frames only) for one frame size and format.
pub struct Deinterlacer {
    ptr: *mut DeintGraph,
    /// The output's time base (half the input's).
    pub out_tb: (i32, i32),
    format: c_int,
    width: c_int,
    height: c_int,
}

// SAFETY: the graph is used by one thread at a time (`&mut self`); its worker threads are
// internal to it.
unsafe impl Send for Deinterlacer {}

impl Deinterlacer {
    /// A graph for frames like `first`, from a stream of time base `tb` and frame `rate`.
    pub fn new(
        first: &Frame,
        tb: (i32, i32),
        rate: (u32, u32),
        threads: u32,
    ) -> Result<Deinterlacer, FfError> {
        let i = first.info();
        let mut ptr = ptr::null_mut();
        let (mut num, mut den) = (0, 0);
        // SAFETY: `first` is a valid frame (read for its size and format only); the shim
        // fills `ptr` and the time base on success.
        check("the bwdif graph", unsafe {
            tern_ff_deint_new(
                &mut ptr,
                first.ptr,
                tb.0,
                tb.1,
                rate.0.min(i32::MAX as u32) as c_int,
                rate.1.clamp(1, i32::MAX as u32) as c_int,
                threads.clamp(1, 16) as c_int,
                &mut num,
                &mut den,
            )
        })?;
        Ok(Deinterlacer {
            ptr,
            out_tb: (num, den),
            format: i.format,
            width: i.width,
            height: i.height,
        })
    }

    /// Whether frames like `info` go through this graph.
    pub fn fits(&self, info: &FrameInfo) -> bool {
        info.format == self.format && info.width == self.width && info.height == self.height
    }

    /// Gives the graph a frame (it takes its own reference), or `None` at the end. A frame
    /// of another format or size than the graph's is refused here (`Err`), not left to
    /// libavfilter.
    pub fn push(&mut self, frame: Option<&mut Frame>) -> Result<(), FfError> {
        if let Some(f) = &frame
            && !self.fits(&f.info())
        {
            return Err(err(
                "a frame of another format or size than the bwdif graph's",
                -22,
            ));
        }
        // SAFETY: the graph is valid; the frame is valid or null (the end); the graph refs it
        // and the shim sets its pts from its best-effort time.
        check("av_buffersrc_add_frame", unsafe {
            tern_ff_deint_push(self.ptr, frame.map_or(ptr::null_mut(), |f| f.ptr))
        })
        .map(|_| ())
    }

    /// The next frame out, `Ok(None)` when it needs more (or is done).
    pub fn pull(&mut self) -> Result<Option<Frame>, FfError> {
        // SAFETY: allocates an empty frame (null on failure).
        let f = unsafe { av_frame_alloc() };
        if f.is_null() {
            return Err(err("av_frame_alloc", -12));
        }
        let frame = Frame { ptr: f };
        // SAFETY: the graph is valid; `frame` is empty and filled by the sink.
        let r = unsafe { tern_ff_deint_pull(self.ptr, frame.ptr) };
        let c = consts();
        if r == c.averror_eagain || r == c.averror_eof {
            Ok(None)
        } else {
            check("av_buffersink_get_frame", r).map(|_| Some(frame))
        }
    }
}

impl Drop for Deinterlacer {
    fn drop(&mut self) {
        // SAFETY: made by tern_ff_deint_new, freed once (frames pulled keep their buffers).
        unsafe { tern_ff_deint_free(&mut self.ptr) };
    }
}

/// libavformat's `spdif` muxer writing IEC 61937 bursts into a byte buffer.
pub struct Spdif {
    oc: *mut AVFormatContext,
    pb: *mut AVIOContext,
    /// The output buffer, from `Box::into_raw` and freed in `Drop`. It is also the
    /// AVIOContext's `opaque`: every access, ours and the write callback's, goes through
    /// this one raw pointer, so none invalidates another.
    out: *mut Vec<u8>,
    /// The timestamp the next packet gets (csrc/ffshim.c `tern_ff_packet_for_muxer`).
    next_ts: i64,
}

// SAFETY: the muxer and its buffer are used by one thread at a time (`&mut self`).
unsafe impl Send for Spdif {}

unsafe extern "C" fn spdif_write(opaque: *mut c_void, buf: *const u8, len: c_int) -> c_int {
    if opaque.is_null() || buf.is_null() || len <= 0 {
        return len.max(0);
    }
    // SAFETY: `opaque` is `Spdif::out` (from `Box::into_raw`), valid until `Spdif`'s Drop,
    // which frees this AVIOContext first. FFmpeg calls this only inside `Spdif::write`
    // (av_write_frame, avio_flush), which holds `&mut Spdif` and touches `*out` nowhere
    // else, so this is the only reference to the Vec while it lives; it comes from the same
    // raw pointer as every other access.
    let out = unsafe { &mut *opaque.cast::<Vec<u8>>() };
    // SAFETY: FFmpeg passes `len` readable bytes at `buf`.
    out.extend_from_slice(unsafe { std::slice::from_raw_parts(buf, len as usize) });
    len
}

impl Spdif {
    /// A muxer for one stream with `par`'s codec; `dtshd_rate` for DTS-HD (0 for core only).
    pub fn new(par: &Params, dtshd_rate: u32) -> Result<Spdif, FfError> {
        let mut oc = ptr::null_mut();
        // SAFETY: `oc` is filled on success; the format name is a static C string.
        check("avformat_alloc_output_context2(spdif)", unsafe {
            avformat_alloc_output_context2(&mut oc, ptr::null(), c"spdif".as_ptr(), ptr::null())
        })?;
        let mut s = Spdif {
            oc,
            pb: ptr::null_mut(),
            out: Box::into_raw(Box::new(Vec::with_capacity(65536))),
            next_ts: 1,
        };
        // SAFETY: the writer keeps `out` as its opaque pointer; `out` outlives it (Drop frees
        // the AVIOContext before the Vec).
        s.pb = unsafe { tern_ff_avio_writer(s.out.cast::<c_void>(), spdif_write, 65536) };
        if s.pb.is_null() {
            return Err(err("avio_alloc_context", -12));
        }
        // SAFETY: both are valid; the muxer writes through `pb` (which we free), to memory
        // only: it may open nothing (no file target).
        unsafe {
            tern_ff_fmt_set_pb(s.oc, s.pb);
            tern_ff_fmt_refuse_io(s.oc);
        }
        // SAFETY: adds one stream with a copy of `par`.
        check("spdif stream", unsafe {
            tern_ff_spdif_stream(s.oc, par.ptr)
        })?;
        let mut opts: *mut AVDictionary = ptr::null_mut();
        if dtshd_rate > 0 {
            let v = CString::new(dtshd_rate.to_string()).map_err(|_| err("dtshd_rate", -22))?;
            // SAFETY: `opts` is a dictionary pointer to fill; key and value NUL-terminated.
            unsafe { av_dict_set(&mut opts, c"dtshd_rate".as_ptr(), v.as_ptr(), 0) };
        }
        // SAFETY: the context is set up; the options are consumed or left in `opts`.
        let r = unsafe { avformat_write_header(s.oc, &mut opts) };
        // SAFETY: frees what is left of the options (null is fine).
        unsafe { av_dict_free(&mut opts) };
        check("avformat_write_header(spdif)", r)?;
        Ok(s)
    }

    /// Packs one packet; the bursts it completes are appended to the output buffer. The
    /// packet's timestamps are replaced by a count the muxer takes without complaint (it
    /// packs from the data alone); the caller has read the demuxer's before.
    pub fn write(&mut self, pkt: &mut Packet) -> Result<(), FfError> {
        let ts = self.next_ts;
        self.next_ts += 1;
        // SAFETY: the packet is ours; the muxer has one stream, 0.
        unsafe { tern_ff_packet_for_muxer(pkt.ptr, 0, ts) };
        // SAFETY: the context is set up; av_write_frame doesn't take the packet's reference.
        check("av_write_frame(spdif)", unsafe {
            av_write_frame(self.oc, pkt.ptr)
        })?;
        // SAFETY: `pb` is the muxer's live I/O context; flushing calls `spdif_write`.
        unsafe { avio_flush(self.pb) };
        Ok(())
    }

    /// Moves the bytes written so far to the end of `dst`; returns where they landed.
    pub fn take_output(&mut self, dst: &mut Vec<u8>) -> std::ops::Range<usize> {
        // SAFETY: `out` is valid until Drop (from `Box::into_raw`). `&mut self` means no
        // `write`, hence no callback, runs while this reference lives, and the reference ends
        // with this function; it comes from the same raw pointer as the callback's.
        let out = unsafe { &mut *self.out };
        let start = dst.len();
        dst.extend_from_slice(out);
        out.clear();
        start..dst.len()
    }
}

impl Drop for Spdif {
    fn drop(&mut self) {
        // SAFETY: the context was allocated by avformat_alloc_output_context2 and doesn't own
        // `pb` (custom I/O); `pb` and its buffer are freed by the shim after it. Each once.
        unsafe {
            avformat_free_context(self.oc);
            tern_ff_avio_free(&mut self.pb);
        }
        // SAFETY: `out` came from `Box::into_raw` in `new` and is freed once, here, after the
        // AVIOContext that pointed to it.
        drop(unsafe { Box::from_raw(self.out) });
    }
}

/// libswresample taking decoded frames of one layout, format and rate to interleaved S32 of
/// the PCM's channels and rate, through tern-core's matrix. It converts only frames of the
/// kind it was built for: swresample reads every input plane that kind has.
pub struct Resampler {
    ptr: *mut SwrContext,
    channels: usize,
    kind: FrameKind,
}

// SAFETY: a resampler is used by one thread at a time (`&mut self`); it holds no thread state.
unsafe impl Send for Resampler {}

/// The most frames one `convert` appends; swresample keeps any more for the next call.
const MAX_CONVERT_FRAMES: usize = 1 << 20;

impl Resampler {
    /// For frames of `frame`'s kind, to `channels` at `rate`; `matrix` has `channels` rows of
    /// the frame's channel count (row-major).
    pub fn new(
        frame: &Frame,
        rate: u32,
        channels: u8,
        matrix: &[f64],
    ) -> Result<Resampler, FfError> {
        let kind = frame.audio_kind();
        if let Some(why) = kind.refusal() {
            return Err(err(format!("no resampler for {why}"), -22));
        }
        let n_in = kind.channels as usize;
        if matrix.len() != n_in * usize::from(channels) || channels == 0 {
            return Err(err(
                format!(
                    "a matrix of {} gains for {n_in} to {channels} channels",
                    matrix.len()
                ),
                -22,
            ));
        }
        let mut code = 0;
        // SAFETY: the frame is a valid audio frame of 1..=16 channels (checked above); the
        // matrix holds `channels` rows of `n_in` gains (checked above), read during the call
        // only; `code` is written.
        let ptr = unsafe {
            tern_ff_swr_new(
                frame.ptr,
                rate.min(i32::MAX as u32) as c_int,
                c_int::from(channels),
                matrix.as_ptr(),
                &mut code,
            )
        };
        if ptr.is_null() {
            return Err(err("swresample setup", code.min(-1)));
        }
        Ok(Resampler {
            ptr,
            channels: usize::from(channels),
            kind,
        })
    }

    /// The kind of frame this resampler takes.
    pub fn kind(&self) -> &FrameKind {
        &self.kind
    }

    /// Converts `frame`, appending S32 frames to `out`; returns the frames appended. A frame
    /// of another kind than the resampler's is refused (`Err`), never read.
    pub fn convert(&mut self, frame: &Frame, out: &mut Vec<u8>) -> Result<usize, FfError> {
        let info = frame.audio();
        if let Some(why) = self.kind.mismatch(&frame.audio_kind()) {
            return Err(err(why, -22));
        }
        if info.nb_samples <= 0 {
            return Ok(0);
        }
        // SAFETY: the context is initialised; a pure computation on it.
        let need = unsafe { tern_ff_swr_out_samples(self.ptr, info.nb_samples) };
        let cap = usize::try_from(need)
            .unwrap_or(0)
            .saturating_add(32)
            .min(MAX_CONVERT_FRAMES);
        let bytes = cap * self.channels * 4;
        let start = out.len();
        out.resize(start + bytes, 0);
        // SAFETY: `out[start..]` has room for `cap` frames of `channels` S32 samples, and
        // swresample writes at most `cap` (≤ 2^20, so it fits a c_int) there, keeping the
        // rest. The frame is an audio frame of the very channel count, layout, sample format
        // and rate the context was built for (checked above against `self.kind`), so the
        // `nb_samples` swresample reads from each of its planes are FFmpeg's own buffers.
        let got = unsafe {
            tern_ff_swr_convert(
                self.ptr,
                frame.ptr.cast_const(),
                out[start..].as_mut_ptr(),
                cap as c_int,
            )
        };
        if got < 0 {
            out.truncate(start);
            return Err(err("swr_convert", got));
        }
        let got = (got as usize).min(cap);
        out.truncate(start + got * self.channels * 4);
        Ok(got)
    }
}

impl Drop for Resampler {
    fn drop(&mut self) {
        // SAFETY: allocated by tern_ff_swr_new, freed once.
        unsafe { tern_ff_swr_free(&mut self.ptr) };
    }
}

/// Tern's demuxer list against FFmpeg itself: built for the Pi only, like this module, so
/// they run where FFmpeg links (a test binary on the Pi), not on the build machine.
#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" {
        fn av_find_input_format(short_name: *const c_char) -> *const c_void;
    }

    /// A file of `bytes` in the temp folder, removed on drop.
    struct Fixture(std::path::PathBuf);

    impl Fixture {
        fn new(name: &str, bytes: &[u8]) -> Fixture {
            let path = std::env::temp_dir().join(format!("tern-ff-{}-{name}", std::process::id()));
            std::fs::write(&path, bytes).expect("the fixture is written");
            Fixture(path)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    /// An IVF file: one VP8 key frame of 16×16, its header alone.
    fn ivf() -> Vec<u8> {
        let frame = [0x10, 0, 0, 0x9d, 0x01, 0x2a, 16, 0, 16, 0];
        let mut v = Vec::new();
        v.extend_from_slice(b"DKIF");
        v.extend_from_slice(&0u16.to_le_bytes()); // version
        v.extend_from_slice(&32u16.to_le_bytes()); // this header's size
        v.extend_from_slice(b"VP80");
        v.extend_from_slice(&16u16.to_le_bytes());
        v.extend_from_slice(&16u16.to_le_bytes());
        // 25 a second, one frame, unused
        for n in [25u32, 1, 1, 0] {
            v.extend_from_slice(&n.to_le_bytes());
        }
        v.extend_from_slice(&(frame.len() as u32).to_le_bytes());
        v.extend_from_slice(&0u64.to_le_bytes()); // pts
        v.extend_from_slice(&frame);
        v
    }

    /// A WAV file, sound alone (not on Tern's list): 16-bit mono at 8 kHz, 64 samples of
    /// silence.
    fn wav() -> Vec<u8> {
        let data = 128u32;
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&(36 + data).to_le_bytes());
        v.extend_from_slice(b"WAVEfmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes()); // PCM
        v.extend_from_slice(&1u16.to_le_bytes()); // mono
        v.extend_from_slice(&8000u32.to_le_bytes());
        v.extend_from_slice(&16000u32.to_le_bytes());
        v.extend_from_slice(&2u16.to_le_bytes());
        v.extend_from_slice(&16u16.to_le_bytes());
        v.extend_from_slice(b"data");
        v.extend_from_slice(&data.to_le_bytes());
        v.resize(v.len() + data as usize, 0);
        v
    }

    /// A Sun AU file (FFmpeg's `au` demuxer, not on Tern's list): 8-bit mono at 8 kHz.
    fn au() -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(b".snd");
        for n in [24u32, 64, 2, 8000, 1] {
            v.extend_from_slice(&n.to_be_bytes());
        }
        v.resize(v.len() + 64, 0x80);
        v
    }

    #[test]
    fn every_demuxer_on_the_list_is_in_ffmpeg() {
        for name in formats::DEMUXERS {
            let c = CString::new(*name).expect("no NUL");
            // SAFETY: a NUL-terminated name; FFmpeg returns a static format or null.
            let f = unsafe { av_find_input_format(c.as_ptr()) };
            assert!(!f.is_null(), "{name}: no such demuxer in this FFmpeg");
        }
    }

    #[test]
    fn a_file_on_the_list_opens() {
        let f = Fixture::new("a.ivf", &ivf());
        let input = Input::open(&f.0).expect("an IVF file opens");
        assert_eq!(input.format_name(), "ivf");
    }

    #[test]
    fn a_file_off_the_list_is_refused_and_named() {
        // even named as a file on the list: the probe goes by its bytes
        for (name, bytes, demuxer) in [
            ("a.au", au(), "au"),
            ("a.ivf", au(), "au"),
            ("a.wav", wav(), "wav"),
        ] {
            let f = Fixture::new(name, &bytes);
            let e = Input::open(&f.0).err().expect("the file is refused");
            assert_eq!(e.code, DEMUXER_NOT_FOUND, "{name}: {e}");
            assert_eq!(e.what, formats::refusal(demuxer));
            let (kind, errno) = crate::backend::open_failure(e.code);
            assert_eq!(kind, tern_core::status::FailureKind::NotMedia);
            assert_eq!(errno, None);
        }
    }

    #[test]
    fn subtitle_text_opens_only_by_a_demuxer_on_the_list() {
        let srt = b"1\n00:00:01,000 --> 00:00:02,000\nHello\n";
        let input = Input::open_memory("a.srt", "srt", srt).expect("SRT opens");
        assert_eq!(input.format_name(), "srt");
        let e = Input::open_memory("a.txt", "tty", srt)
            .err()
            .expect("tty is refused");
        assert_eq!(e.code, DEMUXER_NOT_FOUND);
    }
}
