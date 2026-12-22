// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

// Build glue for src/ff.rs, compiled by build.rs with the target's compiler against the
// sysroot's FFmpeg and ALSA headers (the Pi's rpi-ffmpeg; no Rust declaration of an FFmpeg
// struct exists, so none can drift from the real layout between FFmpeg versions).
//
// - Accessors: FFmpeg's structs are read and written here only, into the small fixed-width
//   structs below, which src/ff.rs mirrors and checks by size at start (tern_ff_sizes).
// - Constants: enum values that change between FFmpeg versions (pixel formats, codec ids).
// - get_format: the decoder's callback, picking AV_PIX_FMT_DRM_PRIME, else (the hardware
//   refuses the stream's format or profile) FFmpeg's software format.
// - Software video: the decoder for a codec by name, its threads, a frame's planes, the
//   pixel format sorted for src/soft.rs, libswscale into a scanout buffer, and a `bwdif`
//   graph (libavfilter) for interlaced frames.
// - Decoded audio: a frame's samples described, and libswresample set up with the matrix
//   tern-core computes (reorder and downmix to the PCM's slots), converting to S32.
// - The log callback, which hands FFmpeg's lines to the program's rate limit.
// - Inputs: a media file through its read-only descriptor, a subtitle file from memory; a
//   file's attachments (fonts); parameters and packets for a stream Tern demuxes itself
//   (VobSub beside the film).
// - _Static_asserts on the ALSA values src/alsa.rs declares by hand (a stable ABI).

#include <errno.h>
#include <stdarg.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdint.h>
#include <string.h>

#include <libavcodec/avcodec.h>
#include <libavfilter/avfilter.h>
#include <libavfilter/buffersink.h>
#include <libavfilter/buffersrc.h>
#include <libavformat/avformat.h>
#include <libavutil/dovi_meta.h>
#include <libavutil/hwcontext.h>
#include <libavutil/hwcontext_drm.h>
#include <libavutil/imgutils.h>
#include <libavutil/log.h>
#include <libavutil/channel_layout.h>
#include <libavutil/mastering_display_metadata.h>
#include <libavutil/avstring.h>
#include <libavutil/opt.h>
#include <libavutil/pixdesc.h>
#include <libavutil/samplefmt.h>
#include <libswresample/swresample.h>
#include <libswscale/swscale.h>

#include <alsa/asoundlib.h>

#define SAME(a, b) _Static_assert((a) == (b), #a " is not " #b)

// --- ALSA (src/alsa.rs) ---
SAME(SND_PCM_STREAM_PLAYBACK, 0);
SAME(SND_PCM_ACCESS_RW_INTERLEAVED, 3);
SAME(SND_PCM_FORMAT_S16_LE, 2);
SAME(SND_PCM_FORMAT_S32_LE, 10);
// channel positions (tern-core src/pcm.rs, `Speaker::alsa`)
SAME(SND_CHMAP_UNKNOWN, 0);
SAME(SND_CHMAP_NA, 1);
SAME(SND_CHMAP_FL, 3);
SAME(SND_CHMAP_FR, 4);
SAME(SND_CHMAP_RL, 5);
SAME(SND_CHMAP_RR, 6);
SAME(SND_CHMAP_FC, 7);
SAME(SND_CHMAP_LFE, 8);
SAME(SND_CHMAP_SL, 9);
SAME(SND_CHMAP_SR, 10);
SAME(SND_CHMAP_RC, 11);
SAME(SND_CHMAP_FLC, 12);
SAME(SND_CHMAP_FRC, 13);
SAME(SND_CHMAP_RLC, 14);
SAME(SND_CHMAP_RRC, 15);

// --- FFmpeg's channel ids (tern-core src/pcm.rs, `chan`) ---
SAME(AV_CHAN_FRONT_LEFT, 0);
SAME(AV_CHAN_FRONT_RIGHT, 1);
SAME(AV_CHAN_FRONT_CENTER, 2);
SAME(AV_CHAN_LOW_FREQUENCY, 3);
SAME(AV_CHAN_BACK_LEFT, 4);
SAME(AV_CHAN_BACK_RIGHT, 5);
SAME(AV_CHAN_FRONT_LEFT_OF_CENTER, 6);
SAME(AV_CHAN_FRONT_RIGHT_OF_CENTER, 7);
SAME(AV_CHAN_BACK_CENTER, 8);
SAME(AV_CHAN_SIDE_LEFT, 9);
SAME(AV_CHAN_SIDE_RIGHT, 10);
SAME(AV_CHAN_TOP_CENTER, 11);
SAME(AV_CHAN_TOP_BACK_RIGHT, 17);
SAME(AV_CHAN_STEREO_LEFT, 29);
SAME(AV_CHAN_WIDE_LEFT, 31);
SAME(AV_CHAN_LOW_FREQUENCY_2, 35);
SAME(AV_CHAN_TOP_SURROUND_RIGHT, 44);
SAME(SND_PCM_NONBLOCK, 1);
SAME(SND_PCM_TSTAMP_ENABLE, 1);
SAME(SND_PCM_TSTAMP_TYPE_MONOTONIC, 1);
SAME(SND_CTL_ELEM_IFACE_PCM, 3);
SAME(SND_CTL_ELEM_IFACE_MIXER, 2);
SAME(SND_PCM_STATE_PREPARED, 2);
SAME(SND_PCM_STATE_RUNNING, 3);
SAME(SND_PCM_STATE_XRUN, 4);
SAME(SND_PCM_STATE_PAUSED, 6);
SAME(SND_PCM_STATE_SUSPENDED, 7);
SAME(SND_PCM_STATE_DISCONNECTED, 8);
SAME(sizeof(snd_pcm_uframes_t), 8);
SAME(sizeof(snd_pcm_sframes_t), 8);
SAME(sizeof(snd_htimestamp_t), 16);
SAME(sizeof(snd_aes_iec958_t), 176);

// --- the structs src/ff.rs mirrors ---

struct tern_ff_consts {
    int64_t nopts;
    int averror_eof, averror_eagain;
    int pix_drm_prime, pix_none;
    int codec_hevc, codec_ac3, codec_eac3, codec_truehd, codec_mlp, codec_dts;
    int media_video, media_audio;
    int hwdevice_drm;
    int trc_pq, trc_hlg;
    int spc_bt709, spc_bt2020_ncl, spc_bt2020_cl, spc_bt470bg, spc_smpte170m;
    int range_jpeg;
    int frame_flag_corrupt, frame_flag_key, frame_flag_interlaced, frame_flag_tff;
    int pkt_flag_key;
    int seek_backward;
    int profile_dts_hd_hra, profile_dts_hd_ma, profile_dts_hd_ma_x, profile_dts_hd_ma_x_imax;
    int profile_eac3_atmos, profile_truehd_atmos, profile_dts_express;
    int sample_fmt_s32;
    int disposition_default, disposition_comment, disposition_hearing_impaired,
        disposition_visual_impaired, disposition_descriptions;
    int discard_all, discard_default, discard_nonref, discard_nonkey;
    int log_quiet, log_error, log_warning, log_info, log_verbose, log_debug;
    int media_subtitle, disposition_forced;
};

struct tern_ff_stream {
    int64_t start_time, duration, bit_rate;
    uint64_t ch_mask; // the native channel mask; 0 for other orders
    int index, tb_num, tb_den, avg_num, avg_den, guess_num, guess_den, disposition;
    int codec_type, codec_id, width, height, format, bits_per_raw_sample, profile;
    int sample_rate, channels;
    int color_range, color_primaries, color_trc, color_space, sar_num, sar_den;
};

struct tern_ff_mastering {
    int prim[3][2][2]; // R, G, B; x, y; num, den
    int white[2][2];
    int min_lum[2], max_lum[2];
    int has_primaries, has_luminance;
};

struct tern_ff_packet {
    int64_t pts, dts, duration;
    int stream_index, flags, size, pad;
};

struct tern_ff_frame {
    int64_t pts, best_effort, duration;
    uint64_t crop_left, crop_top, crop_right, crop_bottom;
    int format, width, height, flags, color_range, color_primaries, color_trc, colorspace;
    int sar_num, sar_den, pict_type, repeat_pict;
};

// A software frame's planes: data from the first row, the distance between rows, the rows
// and the bytes of picture in each (from FFmpeg's own pixel format table).
struct tern_ff_planes {
    const uint8_t *data[4];
    int linesize[4], rows[4], row_bytes[4];
    int nb_planes, pad;
};

// A pixel format sorted for src/soft.rs: `code` is TERN_PIX_*, 0 for anything else.
struct tern_ff_pix {
    int code, depth, rgb, jpeg, hw, pad;
};

struct tern_ff_audio {
    int64_t pts, best_effort;
    int nb_samples, sample_rate, format, nb_channels;
    int chan[16]; // FFmpeg channel ids in the frame's order (the first 16)
};

struct tern_ff_drm {
    uint64_t size[4], modifier[4];
    int64_t plane_offset[4], plane_pitch[4];
    int nb_objects, fd[4], nb_layers;
    uint32_t format;
    int nb_planes, plane_object[4];
};

// One decoded subtitle (AVSubtitle): pts in microseconds (pkt_timebase is set), the display
// times in milliseconds after it, the rectangles, and the decoder's canvas at that point.
struct tern_ff_sub {
    int64_t pts;
    uint32_t start_ms, end_ms;
    int num_rects, width, height, pad;
};

// One rectangle: a bitmap's indices and palette (straight-alpha ARGB), or an ASS event.
struct tern_ff_sub_rect {
    const uint8_t *data;
    const uint32_t *palette;
    const char *ass;
    int type, x, y, w, h, linesize, nb_colors, flags;
};

enum {
    SIZE_CONSTS, SIZE_STREAM, SIZE_MASTERING, SIZE_PACKET, SIZE_FRAME, SIZE_DRM, SIZE_AUDIO,
    SIZE_PLANES, SIZE_PIX, SIZE_SUB, SIZE_SUB_RECT
};

size_t tern_ff_sizeof(int which)
{
    switch (which) {
    case SIZE_CONSTS: return sizeof(struct tern_ff_consts);
    case SIZE_STREAM: return sizeof(struct tern_ff_stream);
    case SIZE_MASTERING: return sizeof(struct tern_ff_mastering);
    case SIZE_PACKET: return sizeof(struct tern_ff_packet);
    case SIZE_FRAME: return sizeof(struct tern_ff_frame);
    case SIZE_DRM: return sizeof(struct tern_ff_drm);
    case SIZE_AUDIO: return sizeof(struct tern_ff_audio);
    case SIZE_PLANES: return sizeof(struct tern_ff_planes);
    case SIZE_PIX: return sizeof(struct tern_ff_pix);
    case SIZE_SUB: return sizeof(struct tern_ff_sub);
    case SIZE_SUB_RECT: return sizeof(struct tern_ff_sub_rect);
    }
    return 0;
}

void tern_ff_consts(struct tern_ff_consts *c)
{
    c->nopts = AV_NOPTS_VALUE;
    c->averror_eof = AVERROR_EOF;
    c->averror_eagain = AVERROR(EAGAIN);
    c->pix_drm_prime = AV_PIX_FMT_DRM_PRIME;
    c->pix_none = AV_PIX_FMT_NONE;
    c->codec_hevc = AV_CODEC_ID_HEVC;
    c->codec_ac3 = AV_CODEC_ID_AC3;
    c->codec_eac3 = AV_CODEC_ID_EAC3;
    c->codec_truehd = AV_CODEC_ID_TRUEHD;
    c->codec_mlp = AV_CODEC_ID_MLP;
    c->codec_dts = AV_CODEC_ID_DTS;
    c->media_video = AVMEDIA_TYPE_VIDEO;
    c->media_audio = AVMEDIA_TYPE_AUDIO;
    c->hwdevice_drm = AV_HWDEVICE_TYPE_DRM;
    c->trc_pq = AVCOL_TRC_SMPTE2084;
    c->trc_hlg = AVCOL_TRC_ARIB_STD_B67;
    c->spc_bt709 = AVCOL_SPC_BT709;
    c->spc_bt2020_ncl = AVCOL_SPC_BT2020_NCL;
    c->spc_bt2020_cl = AVCOL_SPC_BT2020_CL;
    c->spc_bt470bg = AVCOL_SPC_BT470BG;
    c->spc_smpte170m = AVCOL_SPC_SMPTE170M;
    c->range_jpeg = AVCOL_RANGE_JPEG;
    c->frame_flag_corrupt = AV_FRAME_FLAG_CORRUPT;
    c->frame_flag_key = AV_FRAME_FLAG_KEY;
    c->frame_flag_interlaced = AV_FRAME_FLAG_INTERLACED;
    c->frame_flag_tff = AV_FRAME_FLAG_TOP_FIELD_FIRST;
    c->pkt_flag_key = AV_PKT_FLAG_KEY;
    c->seek_backward = AVSEEK_FLAG_BACKWARD;
    c->profile_dts_hd_hra = AV_PROFILE_DTS_HD_HRA;
    c->profile_dts_hd_ma = AV_PROFILE_DTS_HD_MA;
    c->profile_dts_hd_ma_x = AV_PROFILE_DTS_HD_MA_X;
    c->profile_dts_hd_ma_x_imax = AV_PROFILE_DTS_HD_MA_X_IMAX;
    c->profile_eac3_atmos = AV_PROFILE_EAC3_DDP_ATMOS;
    c->profile_truehd_atmos = AV_PROFILE_TRUEHD_ATMOS;
    c->profile_dts_express = AV_PROFILE_DTS_EXPRESS;
    c->sample_fmt_s32 = AV_SAMPLE_FMT_S32;
    c->disposition_default = AV_DISPOSITION_DEFAULT;
    c->disposition_comment = AV_DISPOSITION_COMMENT;
    c->disposition_hearing_impaired = AV_DISPOSITION_HEARING_IMPAIRED;
    c->disposition_visual_impaired = AV_DISPOSITION_VISUAL_IMPAIRED;
    c->disposition_descriptions = AV_DISPOSITION_DESCRIPTIONS;
    c->discard_all = AVDISCARD_ALL;
    c->discard_default = AVDISCARD_DEFAULT;
    c->discard_nonref = AVDISCARD_NONREF;
    c->discard_nonkey = AVDISCARD_NONKEY;
    c->log_quiet = AV_LOG_QUIET;
    c->log_error = AV_LOG_ERROR;
    c->log_warning = AV_LOG_WARNING;
    c->log_info = AV_LOG_INFO;
    c->log_verbose = AV_LOG_VERBOSE;
    c->log_debug = AV_LOG_DEBUG;
    c->media_subtitle = AVMEDIA_TYPE_SUBTITLE;
    c->disposition_forced = AV_DISPOSITION_FORCED;
}

// --- format context ---

int tern_ff_fmt_nb_streams(const AVFormatContext *s) { return (int)s->nb_streams; }
int64_t tern_ff_fmt_duration(const AVFormatContext *s) { return s->duration; }
int64_t tern_ff_fmt_start_time(const AVFormatContext *s) { return s->start_time; }
const char *tern_ff_fmt_name(const AVFormatContext *s) { return s->iformat ? s->iformat->name : ""; }
void tern_ff_fmt_set_pb(AVFormatContext *s, AVIOContext *pb) { s->pb = pb; }

AVCodecParameters *tern_ff_stream_codecpar(AVFormatContext *s, int i)
{
    if (i < 0 || (unsigned)i >= s->nb_streams)
        return NULL;
    return s->streams[i]->codecpar;
}

int tern_ff_stream_info(AVFormatContext *s, int i, struct tern_ff_stream *o)
{
    if (i < 0 || (unsigned)i >= s->nb_streams)
        return -1;
    AVStream *st = s->streams[i];
    AVCodecParameters *p = st->codecpar;
    AVRational g = av_guess_frame_rate(s, st, NULL);
    memset(o, 0, sizeof(*o));
    o->start_time = st->start_time;
    o->duration = st->duration;
    o->bit_rate = p->bit_rate;
    o->index = st->index;
    o->tb_num = st->time_base.num;
    o->tb_den = st->time_base.den;
    o->avg_num = st->avg_frame_rate.num;
    o->avg_den = st->avg_frame_rate.den;
    o->guess_num = g.num;
    o->guess_den = g.den;
    o->disposition = st->disposition;
    o->codec_type = p->codec_type;
    o->codec_id = p->codec_id;
    o->width = p->width;
    o->height = p->height;
    o->format = p->format;
    o->bits_per_raw_sample = p->bits_per_raw_sample;
    o->profile = p->profile;
    o->sample_rate = p->sample_rate;
    o->channels = p->ch_layout.nb_channels;
    o->ch_mask = p->ch_layout.order == AV_CHANNEL_ORDER_NATIVE ? p->ch_layout.u.mask : 0;
    o->color_range = p->color_range;
    o->color_primaries = p->color_primaries;
    o->color_trc = p->color_trc;
    o->color_space = p->color_space;
    o->sar_num = p->sample_aspect_ratio.num;
    o->sar_den = p->sample_aspect_ratio.den;
    return 0;
}

// A stream's metadata tag ("language", "title"), or NULL. The string is the context's, valid
// until its metadata changes (the caller copies it at once).
const char *tern_ff_stream_tag(const AVFormatContext *s, int i, const char *key)
{
    if (i < 0 || (unsigned)i >= s->nb_streams)
        return NULL;
    const AVDictionaryEntry *e = av_dict_get(s->streams[i]->metadata, key, NULL, 0);
    return e ? e->value : NULL;
}

// --- chapters ---

int tern_ff_fmt_nb_chapters(const AVFormatContext *s) { return (int)s->nb_chapters; }

// Chapter i's start in AV_TIME_BASE (microseconds of file time) and its title (NULL when it
// has none; the context's string, copied by the caller at once). -1 when out of range.
int tern_ff_chapter(const AVFormatContext *s, int i, int64_t *start_us, const char **title)
{
    if (i < 0 || (unsigned)i >= s->nb_chapters || !s->chapters[i])
        return -1;
    const AVChapter *c = s->chapters[i];
    if (c->time_base.num <= 0 || c->time_base.den <= 0)
        return -1;
    *start_us = av_rescale_q(c->start, c->time_base, AV_TIME_BASE_Q);
    const AVDictionaryEntry *e = av_dict_get(c->metadata, "title", NULL, 0);
    *title = e ? e->value : NULL;
    return 0;
}

void tern_ff_stream_set_discard(AVFormatContext *s, int i, int discard)
{
    if (i >= 0 && (unsigned)i < s->nb_streams)
        s->streams[i]->discard = discard;
}

static void mastering_out(const AVMasteringDisplayMetadata *m, struct tern_ff_mastering *o)
{
    memset(o, 0, sizeof(*o));
    for (int c = 0; c < 3; c++)
        for (int xy = 0; xy < 2; xy++) {
            o->prim[c][xy][0] = m->display_primaries[c][xy].num;
            o->prim[c][xy][1] = m->display_primaries[c][xy].den;
        }
    for (int xy = 0; xy < 2; xy++) {
        o->white[xy][0] = m->white_point[xy].num;
        o->white[xy][1] = m->white_point[xy].den;
    }
    o->min_lum[0] = m->min_luminance.num;
    o->min_lum[1] = m->min_luminance.den;
    o->max_lum[0] = m->max_luminance.num;
    o->max_lum[1] = m->max_luminance.den;
    o->has_primaries = m->has_primaries;
    o->has_luminance = m->has_luminance;
}

// The container's side data (Matroska, MP4): known before the first frame.
int tern_ff_par_mastering(const AVCodecParameters *p, struct tern_ff_mastering *o)
{
    const AVPacketSideData *sd = av_packet_side_data_get(p->coded_side_data, p->nb_coded_side_data,
                                                         AV_PKT_DATA_MASTERING_DISPLAY_METADATA);
    if (!sd || sd->size < sizeof(AVMasteringDisplayMetadata))
        return 0;
    mastering_out((const AVMasteringDisplayMetadata *)sd->data, o);
    return 1;
}

int tern_ff_par_cll(const AVCodecParameters *p, unsigned *max_cll, unsigned *max_fall)
{
    const AVPacketSideData *sd = av_packet_side_data_get(p->coded_side_data, p->nb_coded_side_data,
                                                         AV_PKT_DATA_CONTENT_LIGHT_LEVEL);
    if (!sd || sd->size < sizeof(AVContentLightMetadata))
        return 0;
    const AVContentLightMetadata *l = (const AVContentLightMetadata *)sd->data;
    *max_cll = l->MaxCLL;
    *max_fall = l->MaxFALL;
    return 1;
}

// Dolby Vision configuration: profile * 100 + base-layer compatibility id, or -1.
int tern_ff_par_dovi(const AVCodecParameters *p)
{
    const AVPacketSideData *sd = av_packet_side_data_get(p->coded_side_data, p->nb_coded_side_data,
                                                         AV_PKT_DATA_DOVI_CONF);
    if (!sd || sd->size < sizeof(AVDOVIDecoderConfigurationRecord))
        return -1;
    const AVDOVIDecoderConfigurationRecord *d = (const AVDOVIDecoderConfigurationRecord *)sd->data;
    return d->dv_profile * 100 + d->dv_bl_signal_compatibility_id;
}

// Dolby Vision configuration: the level (1 to 13), or -1 without a record.
int tern_ff_par_dovi_level(const AVCodecParameters *p)
{
    const AVPacketSideData *sd = av_packet_side_data_get(p->coded_side_data, p->nb_coded_side_data,
                                                         AV_PKT_DATA_DOVI_CONF);
    if (!sd || sd->size < sizeof(AVDOVIDecoderConfigurationRecord))
        return -1;
    return ((const AVDOVIDecoderConfigurationRecord *)sd->data)->dv_level;
}

// A packet's bytes: its data (null when none) and their count in *size. They stay the
// packet's, valid while it is neither changed nor freed.
const uint8_t *tern_ff_packet_data(const AVPacket *p, int *size)
{
    *size = p->data && p->size > 0 ? p->size : 0;
    return *size > 0 ? p->data : NULL;
}

// Fills an empty packet with a copy of `size` bytes, shown at `pts`. 0, or an AVERROR (the
// packet then stays empty).
int tern_ff_packet_fill(AVPacket *p, const uint8_t *data, int size, int64_t pts)
{
    int ret = size > 0 ? av_new_packet(p, size) : AVERROR(EINVAL);
    if (ret < 0)
        return ret;
    memcpy(p->data, data, size);
    p->pts = p->dts = pts;
    p->flags |= AV_PKT_FLAG_KEY;
    return 0;
}

// Makes fresh parameters those of a subtitle stream: its codec and a copy of its extradata,
// with the zeroed padding FFmpeg's decoders read past. 0, or an AVERROR.
int tern_ff_par_subtitle(AVCodecParameters *par, int codec_id, const uint8_t *extra, int size)
{
    if (size < 0 || size > (1 << 20) || par->extradata)
        return AVERROR(EINVAL);
    par->codec_type = AVMEDIA_TYPE_SUBTITLE;
    par->codec_id = codec_id;
    if (size == 0)
        return 0;
    par->extradata = av_mallocz((size_t)size + AV_INPUT_BUFFER_PADDING_SIZE);
    if (!par->extradata)
        return AVERROR(ENOMEM);
    memcpy(par->extradata, extra, size);
    par->extradata_size = size;
    return 0;
}

// Whether a packet carries HDR10+ metadata from its container (Matroska's BlockAdditional,
// which the demuxer gives as side data): 1 or 0.
int tern_ff_packet_hdr10plus(const AVPacket *p)
{
    size_t n = 0;
    return av_packet_get_side_data(p, AV_PKT_DATA_DYNAMIC_HDR10_PLUS, &n) != NULL && n > 0;
}

// The frame's side data (SEI): when the container has none.
int tern_ff_frame_mastering(const AVFrame *f, struct tern_ff_mastering *o)
{
    const AVFrameSideData *sd = av_frame_get_side_data(f, AV_FRAME_DATA_MASTERING_DISPLAY_METADATA);
    if (!sd || sd->size < sizeof(AVMasteringDisplayMetadata))
        return 0;
    mastering_out((const AVMasteringDisplayMetadata *)sd->data, o);
    return 1;
}

int tern_ff_frame_cll(const AVFrame *f, unsigned *max_cll, unsigned *max_fall)
{
    const AVFrameSideData *sd = av_frame_get_side_data(f, AV_FRAME_DATA_CONTENT_LIGHT_LEVEL);
    if (!sd || sd->size < sizeof(AVContentLightMetadata))
        return 0;
    const AVContentLightMetadata *l = (const AVContentLightMetadata *)sd->data;
    *max_cll = l->MaxCLL;
    *max_fall = l->MaxFALL;
    return 1;
}

// --- packets ---

void tern_ff_packet_info(const AVPacket *p, struct tern_ff_packet *o)
{
    o->pts = p->pts;
    o->dts = p->dts;
    o->duration = p->duration;
    o->stream_index = p->stream_index;
    o->flags = p->flags;
    o->size = p->size;
    o->pad = 0;
}

// Readies a demuxed packet for the spdif muxer: its stream, and timestamps the muxer can't
// complain about. spdif (AVFMT_NOTIMESTAMPS) packs from the packet's data alone (spdifenc.c
// reads no pts, dts or duration; TrueHD's MAT padding comes from the access units' own input
// timing), but libavformat's generic checks still log an error for every dts that doesn't
// increase (mux.c compute_muxer_pkt_fields), which Matroska's millisecond TrueHD timestamps
// do every sixth packet: 200 lines a second. `ts` is the caller's counter, strictly
// increasing per muxer. The player's clock never reads these fields: it keeps the demuxer's
// timestamps, taken before the packet came here.
void tern_ff_packet_for_muxer(AVPacket *p, int stream_index, int64_t ts)
{
    p->stream_index = stream_index;
    p->pts = ts;
    p->dts = ts;
    p->duration = 0;
}

// --- frames ---

void tern_ff_frame_info(const AVFrame *f, struct tern_ff_frame *o)
{
    memset(o, 0, sizeof(*o));
    o->pts = f->pts;
    o->best_effort = f->best_effort_timestamp;
    o->duration = f->duration;
    o->crop_left = f->crop_left;
    o->crop_top = f->crop_top;
    o->crop_right = f->crop_right;
    o->crop_bottom = f->crop_bottom;
    o->format = f->format;
    o->width = f->width;
    o->height = f->height;
    o->flags = f->flags;
    o->color_range = f->color_range;
    o->color_primaries = f->color_primaries;
    o->color_trc = f->color_trc;
    o->colorspace = f->colorspace;
    o->sar_num = f->sample_aspect_ratio.num;
    o->sar_den = f->sample_aspect_ratio.den;
    o->pict_type = f->pict_type;
    o->repeat_pict = f->repeat_pict;
}

// The DRM PRIME descriptor of a hardware frame (data[0]), layer 0. -1 when the frame is not
// DRM PRIME or the descriptor is out of range.
int tern_ff_frame_drm(const AVFrame *f, struct tern_ff_drm *o)
{
    memset(o, 0, sizeof(*o));
    if (f->format != AV_PIX_FMT_DRM_PRIME || !f->data[0])
        return -1;
    const AVDRMFrameDescriptor *d = (const AVDRMFrameDescriptor *)f->data[0];
    if (d->nb_objects < 1 || d->nb_objects > 4 || d->nb_layers < 1)
        return -1;
    const AVDRMLayerDescriptor *l = &d->layers[0];
    if (l->nb_planes < 1 || l->nb_planes > 4)
        return -1;
    o->nb_objects = d->nb_objects;
    for (int i = 0; i < d->nb_objects; i++) {
        o->fd[i] = d->objects[i].fd;
        o->size[i] = d->objects[i].size;
        o->modifier[i] = d->objects[i].format_modifier;
    }
    o->nb_layers = d->nb_layers;
    o->format = l->format;
    o->nb_planes = l->nb_planes;
    for (int i = 0; i < l->nb_planes; i++) {
        if (l->planes[i].object_index < 0 || l->planes[i].object_index >= d->nb_objects)
            return -1;
        o->plane_object[i] = l->planes[i].object_index;
        o->plane_offset[i] = l->planes[i].offset;
        o->plane_pitch[i] = l->planes[i].pitch;
    }
    return 0;
}

// --- the decoder ---

// FFmpeg offers the formats it can output; the V4L2 request hwaccel adds DRM_PRIME when it
// takes the stream. Without it (4:2:2, 4:4:4, 12-bit HEVC: profiles the Pi's block doesn't
// decode) the context decodes in software: FFmpeg's default choice, the first format that
// is not a hardware one. src/hw.rs copies those frames like any software decoder's.
static enum AVPixelFormat get_drm_prime(AVCodecContext *ctx, const enum AVPixelFormat *fmts)
{
    char offered[256] = "";
    enum AVPixelFormat chosen = AV_PIX_FMT_NONE;
    for (const enum AVPixelFormat *p = fmts; *p != AV_PIX_FMT_NONE; p++) {
        const char *name = av_get_pix_fmt_name(*p);
        size_t used = strlen(offered);
        if (used + 24 < sizeof(offered))
            snprintf(offered + used, sizeof(offered) - used, "%s%s", used ? " " : "", name ? name : "?");
        if (*p == AV_PIX_FMT_DRM_PRIME)
            chosen = *p;
    }
    if (chosen == AV_PIX_FMT_NONE) {
        chosen = avcodec_default_get_format(ctx, fmts);
        const char *name = av_get_pix_fmt_name(chosen);
        av_log(ctx, AV_LOG_WARNING,
               "tern: get_format offered [%s]: no hardware path, decoding in software as %s\n",
               offered, name ? name : "nothing");
        return chosen;
    }
    av_log(ctx, AV_LOG_INFO, "tern: get_format offered [%s], chose drm_prime\n", offered);
    return chosen;
}

int tern_ff_decoder_setup(AVCodecContext *ctx, AVBufferRef *hw, int threads, int extra_hw_frames,
                          int tb_num, int tb_den)
{
    if (hw) {
        ctx->hw_device_ctx = av_buffer_ref(hw);
        if (!ctx->hw_device_ctx)
            return AVERROR(ENOMEM);
    }
    ctx->get_format = get_drm_prime;
    ctx->thread_count = threads;
    ctx->extra_hw_frames = extra_hw_frames;
    ctx->pkt_timebase = (AVRational){tb_num, tb_den};
    return 0;
}

int tern_ff_decoder_pix_fmt(const AVCodecContext *ctx) { return ctx->pix_fmt; }
int tern_ff_decoder_sw_pix_fmt(const AVCodecContext *ctx) { return ctx->sw_pix_fmt; }

// --- software video ---

// The decoder for a codec on the CPU, chosen by name where the build has several (the
// native AV1 decoder is hardware-only: "Your platform doesn't support hardware accelerated
// AV1 decoding"; libdav1d decodes it; the v4l2m2m wrappers have no device on the Pi 5), so
// a change in FFmpeg's registration order can't move the choice. NULL without one.
const AVCodec *tern_ff_soft_decoder(int codec_id)
{
    const char *name = NULL;
    switch (codec_id) {
    case AV_CODEC_ID_H264: name = "h264"; break;
    case AV_CODEC_ID_HEVC: name = "hevc"; break;
    case AV_CODEC_ID_VC1: name = "vc1"; break;
    case AV_CODEC_ID_WMV3: name = "wmv3"; break;
    case AV_CODEC_ID_MPEG1VIDEO: name = "mpeg1video"; break;
    case AV_CODEC_ID_MPEG2VIDEO: name = "mpeg2video"; break;
    case AV_CODEC_ID_MPEG4: name = "mpeg4"; break;
    case AV_CODEC_ID_MSMPEG4V3: name = "msmpeg4"; break;
    case AV_CODEC_ID_VP8: name = "vp8"; break;
    case AV_CODEC_ID_VP9: name = "vp9"; break;
    case AV_CODEC_ID_AV1: return avcodec_find_decoder_by_name("libdav1d");
    default: break;
    }
    const AVCodec *c = name ? avcodec_find_decoder_by_name(name) : NULL;
    if (!c)
        c = avcodec_find_decoder(codec_id);
    if (c && (c->capabilities & AV_CODEC_CAP_HARDWARE))
        return NULL;
    return c;
}

const char *tern_ff_codec_name(const AVCodec *c) { return c ? c->name : ""; }

// A codec id by its descriptor's name ("h264"); AV_CODEC_ID_NONE for an unknown name.
int tern_ff_codec_id(const char *name)
{
    const AVCodecDescriptor *d = avcodec_descriptor_get_by_name(name);
    return d ? (int)d->id : (int)AV_CODEC_ID_NONE;
}

// The threading a decoder offers: 1 frame threads, 2 slice threads, 4 its own (dav1d).
int tern_ff_codec_threads(const AVCodec *c)
{
    if (!c)
        return 0;
    return ((c->capabilities & AV_CODEC_CAP_FRAME_THREADS) ? 1 : 0) |
           ((c->capabilities & AV_CODEC_CAP_SLICE_THREADS) ? 2 : 0) |
           ((c->capabilities & AV_CODEC_CAP_OTHER_THREADS) ? 4 : 0);
}

// A software decoder's context before avcodec_open2: `threads` of frame and slice threading
// (libdav1d takes the count as its own), no low-delay mode (it turns frame threads off),
// FFmpeg's error concealment (guess motion vectors, deblock), and the stream's time base
// for packets.
int tern_ff_soft_decoder_setup(AVCodecContext *ctx, int threads, int tb_num, int tb_den)
{
    ctx->thread_count = threads;
    ctx->thread_type = FF_THREAD_FRAME | FF_THREAD_SLICE;
    ctx->flags &= ~AV_CODEC_FLAG_LOW_DELAY;
    ctx->error_concealment = FF_EC_GUESS_MVS | FF_EC_DEBLOCK;
    ctx->pkt_timebase = (AVRational){tb_num, tb_den};
    return 0;
}

// The threading an open decoder uses: its thread count, and 1 frame or 2 slice threading
// (0: none, or the decoder's own threads, as libdav1d's).
void tern_ff_decoder_threading(const AVCodecContext *ctx, int *count, int *type)
{
    *count = ctx->thread_count;
    *type = ctx->active_thread_type & (FF_THREAD_FRAME | FF_THREAD_SLICE);
}

// The catch-up levers (src/soft.rs `CatchUp`): 0 everything, 1 no loop filter on
// non-reference frames, 2 non-reference frames skipped, 3 key frames only.
void tern_ff_decoder_catch_up(AVCodecContext *ctx, int level)
{
    ctx->skip_loop_filter = level >= 1 ? AVDISCARD_NONREF : AVDISCARD_DEFAULT;
    ctx->skip_frame = level >= 3 ? AVDISCARD_NONKEY : level >= 2 ? AVDISCARD_NONREF : AVDISCARD_DEFAULT;
}

enum {
    TERN_PIX_OTHER = 0,
    TERN_PIX_YUV420P = 1,
    TERN_PIX_YUV422P = 2,
    TERN_PIX_YUV444P = 3,
    TERN_PIX_NV12 = 4,
    TERN_PIX_NV16 = 5,
    TERN_PIX_P010 = 6,
    TERN_PIX_YUV420P10 = 7,
    TERN_PIX_YUV420P12 = 8,
};

int tern_ff_pix_kind(int fmt, struct tern_ff_pix *o)
{
    memset(o, 0, sizeof(*o));
    const AVPixFmtDescriptor *d = av_pix_fmt_desc_get(fmt);
    if (!d)
        return -1;
    o->hw = (d->flags & AV_PIX_FMT_FLAG_HWACCEL) != 0;
    o->rgb = (d->flags & AV_PIX_FMT_FLAG_RGB) != 0;
    for (int i = 0; i < d->nb_components; i++)
        if (d->comp[i].depth > o->depth)
            o->depth = d->comp[i].depth;
    switch (fmt) {
    case AV_PIX_FMT_YUV420P: o->code = TERN_PIX_YUV420P; break;
    case AV_PIX_FMT_YUVJ420P: o->code = TERN_PIX_YUV420P; o->jpeg = 1; break;
    case AV_PIX_FMT_YUV422P: o->code = TERN_PIX_YUV422P; break;
    case AV_PIX_FMT_YUVJ422P: o->code = TERN_PIX_YUV422P; o->jpeg = 1; break;
    case AV_PIX_FMT_YUV444P: o->code = TERN_PIX_YUV444P; break;
    case AV_PIX_FMT_YUVJ444P: o->code = TERN_PIX_YUV444P; o->jpeg = 1; break;
    case AV_PIX_FMT_NV12: o->code = TERN_PIX_NV12; break;
    case AV_PIX_FMT_NV16: o->code = TERN_PIX_NV16; break;
    case AV_PIX_FMT_P010LE: o->code = TERN_PIX_P010; break;
    case AV_PIX_FMT_YUV420P10LE: o->code = TERN_PIX_YUV420P10; break;
    case AV_PIX_FMT_YUV420P12LE: o->code = TERN_PIX_YUV420P12; break;
    case AV_PIX_FMT_YUVJ411P:
    case AV_PIX_FMT_YUVJ440P: o->jpeg = 1; break;
    default: break;
    }
    return 0;
}

int tern_ff_frame_planes(const AVFrame *f, struct tern_ff_planes *o)
{
    memset(o, 0, sizeof(*o));
    const AVPixFmtDescriptor *d = av_pix_fmt_desc_get(f->format);
    if (!d || (d->flags & AV_PIX_FMT_FLAG_HWACCEL) || f->width <= 0 || f->height <= 0)
        return -1;
    int n = av_pix_fmt_count_planes(f->format);
    int lines[4] = {0};
    if (n < 1 || n > 4 || av_image_fill_linesizes(lines, f->format, f->width) < 0)
        return -1;
    for (int i = 0; i < n; i++) {
        // a negative linesize (a picture stored bottom up) is refused too
        if (!f->data[i] || lines[i] <= 0 || f->linesize[i] < lines[i])
            return -1;
        o->data[i] = f->data[i];
        o->linesize[i] = f->linesize[i];
        o->rows[i] = (i == 1 || i == 2) ? AV_CEIL_RSHIFT(f->height, d->log2_chroma_h) : f->height;
        o->row_bytes[i] = lines[i];
    }
    o->nb_planes = n;
    return 0;
}

// libswscale from `fmt` to yuv420p (TERN_PIX_YUV420P) or yuv420p10le (TERN_PIX_YUV420P10),
// same size. NULL when it can't.
SwsContext *tern_ff_sws_new(int fmt, int width, int height, int target)
{
    enum AVPixelFormat dst = target == TERN_PIX_YUV420P10 ? AV_PIX_FMT_YUV420P10LE : AV_PIX_FMT_YUV420P;
    return sws_getContext(width, height, fmt, width, height, dst, SWS_BICUBIC, NULL, NULL, NULL);
}

// Converts `f` (the format and size the context was made for: the caller checks) into a
// buffer of three planes at `dst + offset[i]`, `pitch[i]` apart (the caller checked they
// fit). Returns the rows written or an AVERROR.
int tern_ff_sws_convert(SwsContext *s, const AVFrame *f, uint8_t *dst, const uint32_t offset[3],
                        const uint32_t pitch[3])
{
    uint8_t *planes[4] = {dst + offset[0], dst + offset[1], dst + offset[2], NULL};
    int strides[4] = {(int)pitch[0], (int)pitch[1], (int)pitch[2], 0};
    return sws_scale(s, (const uint8_t *const *)f->data, f->linesize, 0, f->height, planes, strides);
}

void tern_ff_sws_free(SwsContext *s) { sws_freeContext(s); }

// --- deinterlacing: buffer -> bwdif -> buffersink ---
//
// bwdif in send-field mode (one frame per field), its parity from each frame, only frames
// flagged interlaced (progressive ones pass), with the filter's slice threads. The buffer
// source is told the frame rate: without it the doubled-rate timestamps come out wrong
// (docs/logs/2026-12-12-playback-gaps-recipe.md, 1.6). Output timestamps are in the sink's
// time base (half the input's).

struct tern_ff_deint {
    AVFilterGraph *graph;
    AVFilterContext *src, *sink;
};

void tern_ff_deint_free(struct tern_ff_deint **pd)
{
    if (!pd || !*pd)
        return;
    avfilter_graph_free(&(*pd)->graph);
    av_freep(pd);
}

int tern_ff_deint_new(struct tern_ff_deint **out, const AVFrame *f, int tb_num, int tb_den,
                      int rate_num, int rate_den, int threads, int *out_tb_num, int *out_tb_den)
{
    char args[256];
    AVFilterContext *bw = NULL;
    int r;
    *out = NULL;
    const AVFilter *buffer = avfilter_get_by_name("buffer");
    const AVFilter *sink = avfilter_get_by_name("buffersink");
    const AVFilter *bwdif = avfilter_get_by_name("bwdif");
    if (!buffer || !sink || !bwdif)
        return AVERROR_FILTER_NOT_FOUND;
    struct tern_ff_deint *d = av_mallocz(sizeof(*d));
    if (!d)
        return AVERROR(ENOMEM);
    d->graph = avfilter_graph_alloc();
    if (!d->graph) {
        av_free(d);
        return AVERROR(ENOMEM);
    }
    d->graph->nb_threads = threads;
    snprintf(args, sizeof(args),
             "video_size=%dx%d:pix_fmt=%d:time_base=%d/%d:pixel_aspect=%d/%d:frame_rate=%d/%d"
             ":colorspace=%d:range=%d",
             f->width, f->height, f->format, tb_num, tb_den,
             f->sample_aspect_ratio.num > 0 ? f->sample_aspect_ratio.num : 1,
             f->sample_aspect_ratio.den > 0 ? f->sample_aspect_ratio.den : 1, rate_num, rate_den,
             (int)f->colorspace, (int)f->color_range);
    if ((r = avfilter_graph_create_filter(&d->src, buffer, "in", args, NULL, d->graph)) < 0 ||
        (r = avfilter_graph_create_filter(&bw, bwdif, "bwdif", "mode=send_field:parity=auto:deint=interlaced",
                                          NULL, d->graph)) < 0 ||
        (r = avfilter_graph_create_filter(&d->sink, sink, "out", NULL, NULL, d->graph)) < 0 ||
        (r = avfilter_link(d->src, 0, bw, 0)) < 0 || (r = avfilter_link(bw, 0, d->sink, 0)) < 0 ||
        (r = avfilter_graph_config(d->graph, NULL)) < 0) {
        tern_ff_deint_free(&d);
        return r;
    }
    AVRational tb = av_buffersink_get_time_base(d->sink);
    *out_tb_num = tb.num;
    *out_tb_den = tb.den;
    *out = d;
    return 0;
}

// Gives the graph a frame (it keeps its own reference; the best-effort time becomes the
// pts, which is what the filter reads), or NULL at the end of the stream.
int tern_ff_deint_push(struct tern_ff_deint *d, AVFrame *f)
{
    if (f && f->best_effort_timestamp != AV_NOPTS_VALUE)
        f->pts = f->best_effort_timestamp;
    return av_buffersrc_add_frame_flags(d->src, f, AV_BUFFERSRC_FLAG_KEEP_REF);
}

// A frame out of the graph into `f` (empty), or AVERROR(EAGAIN) / AVERROR_EOF.
int tern_ff_deint_pull(struct tern_ff_deint *d, AVFrame *f) { return av_buffersink_get_frame(d->sink, f); }

// Whether this FFmpeg has the bwdif filter (for --probe and the log).
int tern_ff_has_bwdif(void) { return avfilter_get_by_name("bwdif") != NULL; }

// Whether the HEVC decoder has a hardware config for DRM device contexts (the V4L2 request
// hwaccel on the Pi).
int tern_ff_hevc_drm_hwaccel(void)
{
    const AVCodec *c = avcodec_find_decoder(AV_CODEC_ID_HEVC);
    if (!c)
        return -1;
    for (int i = 0;; i++) {
        const AVCodecHWConfig *h = avcodec_get_hw_config(c, i);
        if (!h)
            return 0;
        if (h->device_type == AV_HWDEVICE_TYPE_DRM && h->pix_fmt == AV_PIX_FMT_DRM_PRIME)
            return 1;
    }
}

// --- FFmpeg's log, through the program's rate limit ---
//
// FFmpeg's default callback writes every line to stderr, the journal; one repeated warning
// can turn the Pi's runtime journal (in RAM) over in seconds. This one formats the line as the
// default would (the "[class @ 0x...]" prefix, a line's parts joined by the caller) and hands
// it to `sink` (src/ff.rs), which rate-limits it (src/fflog.rs). Levels above
// av_log_get_level() are dropped here, as the default callback does (after masking off the
// colour bits a level may carry, AV_LOG_C).

typedef void (*tern_ff_log_sink)(int level, const char *line);

static _Atomic(tern_ff_log_sink) log_sink;

static void log_callback(void *avcl, int level, const char *fmt, va_list vl)
{
    // whether the next part starts a line, per thread as FFmpeg's own callback keeps it
    static _Thread_local int print_prefix = 1;
    char line[1024];
    tern_ff_log_sink sink = atomic_load(&log_sink);
    if (level >= 0)
        level &= 0xff;
    if (!sink || level > av_log_get_level())
        return;
    int n = av_log_format_line2(avcl, level, fmt, vl, line, sizeof line, &print_prefix);
    // a part cut to the buffer keeps its line's end (print_prefix says the whole part ended
    // one), so the next line isn't joined onto it
    if (n >= (int)sizeof line && print_prefix)
        line[sizeof line - 2] = '\n';
    sink(level, line);
}

void tern_ff_log_to(tern_ff_log_sink sink)
{
    atomic_store(&log_sink, sink);
    av_log_set_callback(log_callback);
}

// --- the demuxer's input: a read-only descriptor, never a path ---
//
// Tern never writes to a network share, and FFmpeg opens nothing by itself
// (docs/tern-shell/architecture.md, "Read-only media"). The file is opened by
// tern_core::readonly::MediaFile (O_RDONLY); FFmpeg's `fd` protocol reads a dup of that
// descriptor (libavformat/file.c fd_open, F_DUPFD_CLOEXEC), which shares its read-only open
// file description. The AVIOContext is the format context's custom I/O, so
// avformat_open_input opens nothing (demux.c init_input) and probes with `name` (the path,
// for its extension); `io_open` refuses every other open a demuxer asks for (HLS or DASH
// segments, MOV external references, image sequences: all go through s->io_open).
//
// Only the demuxers on Tern's list open (`formats`: comma-separated, from tern-media's
// formats.rs). The file is probed here first, so a format outside the list is refused before
// its demuxer reads a byte and named to the caller; the list is also the context's
// `format_whitelist`, which avformat_open_input checks itself (demux.c).

static int refuse_io_open(AVFormatContext *s, AVIOContext **pb, const char *url, int flags,
                          AVDictionary **options)
{
    (void)pb;
    (void)options;
    av_log(s, AV_LOG_ERROR, "tern: not opening '%s' (flags %d): only the file itself is read\n", url,
           flags);
    return AVERROR(EPERM);
}

void tern_ff_fmt_refuse_io(AVFormatContext *s) { s->io_open = refuse_io_open; }

// On success *ps is the open input and *ppb its I/O, which the caller closes after it; on
// failure both stay NULL. A file FFmpeg probes as a demuxer outside `formats` fails with
// AVERROR_DEMUXER_NOT_FOUND and that demuxer's name in `refused` (`refused_len` bytes,
// NUL-terminated; empty on any other outcome).
int tern_ff_open_input_fd(AVFormatContext **ps, AVIOContext **ppb, int fd, const char *name,
                          const char *formats, char *refused, int refused_len)
{
    char num[16];
    AVDictionary *o = NULL;
    AVIOContext *pb = NULL;
    const AVInputFormat *fmt = NULL;
    *ps = NULL;
    *ppb = NULL;
    if (refused_len > 0)
        refused[0] = 0;
    snprintf(num, sizeof num, "%d", fd);
    av_dict_set(&o, "fd", num, 0);
    av_dict_set(&o, "protocol_whitelist", "fd", 0);
    int r = avio_open2(&pb, "fd:", AVIO_FLAG_READ, NULL, &o);
    av_dict_free(&o);
    if (r < 0)
        return r;
    AVFormatContext *s = avformat_alloc_context();
    if (!s) {
        avio_closep(&pb);
        return AVERROR(ENOMEM);
    }
    s->pb = pb;
    s->flags |= AVFMT_FLAG_CUSTOM_IO;
    s->io_open = refuse_io_open;
    // as avformat_open_input would probe (demux.c init_input): the bytes read stay in `pb`
    r = av_probe_input_buffer2(pb, &fmt, name, s, 0, 0);
    if (r >= 0 && av_match_list(fmt->name, formats, ',') <= 0) {
        if (refused_len > 0)
            av_strlcpy(refused, fmt->name, refused_len);
        r = AVERROR_DEMUXER_NOT_FOUND;
    }
    if (r < 0) {
        // the context never opened: freeing it leaves the custom I/O alone
        avformat_free_context(s);
        avio_closep(&pb);
        return r;
    }
    av_dict_set(&o, "protocol_whitelist", "fd", 0);
    av_dict_set(&o, "format_whitelist", formats, 0);
    r = avformat_open_input(&s, name, fmt, &o);
    av_dict_free(&o);
    if (r < 0) {
        // avformat_open_input freed `s`; custom I/O is the caller's to close
        avio_closep(&pb);
        return r;
    }
    *ps = s;
    *ppb = pb;
    return 0;
}

void tern_ff_avio_close(AVIOContext **pb) { avio_closep(pb); }

// --- a subtitle file beside the media, read whole by Rust (through its read-only opener)
// and decoded to UTF-8, demuxed from memory: no file is opened here either ---

typedef struct MemInput {
    uint8_t *data;
    int64_t size, pos;
} MemInput;

static int mem_read(void *opaque, uint8_t *buf, int n)
{
    MemInput *m = opaque;
    int64_t left = m->size - m->pos;
    if (left <= 0)
        return AVERROR_EOF;
    if (n > left)
        n = (int)left;
    memcpy(buf, m->data + m->pos, n);
    m->pos += n;
    return n;
}

static int64_t mem_seek(void *opaque, int64_t offset, int whence)
{
    MemInput *m = opaque;
    if (whence & AVSEEK_SIZE)
        return m->size;
    int64_t to;
    switch (whence & ~AVSEEK_FORCE) {
    case SEEK_SET: to = offset; break;
    case SEEK_CUR: to = m->pos + offset; break;
    case SEEK_END: to = m->size + offset; break;
    default: return AVERROR(EINVAL);
    }
    if (to < 0 || to > m->size)
        return AVERROR(EINVAL);
    m->pos = to;
    return to;
}

// Frees a memory input's I/O, its buffer and its copy of the data.
void tern_ff_avio_mem_close(AVIOContext **ppb)
{
    if (!ppb || !*ppb)
        return;
    MemInput *m = (*ppb)->opaque;
    if (m) {
        av_freep(&m->data);
        av_freep(&m);
    }
    av_freep(&(*ppb)->buffer);
    avio_context_free(ppb);
}

// Opens `size` bytes (copied) as an input named `name`, demuxed by FFmpeg's demuxer
// `format` (the file's name says what it is: nothing is probed), which must be one of
// `formats` (Tern's list, as for a file). On success *ps is the open input and *ppb its I/O,
// which the caller closes after it with tern_ff_avio_mem_close; on failure both stay NULL.
int tern_ff_open_input_mem(AVFormatContext **ps, AVIOContext **ppb, const uint8_t *data,
                           int64_t size, const char *name, const char *format,
                           const char *formats)
{
    *ps = NULL;
    *ppb = NULL;
    if (size < 0 || size > (1 << 26))
        return AVERROR(EINVAL);
    const AVInputFormat *fmt = av_find_input_format(format);
    if (!fmt || av_match_list(fmt->name, formats, ',') <= 0)
        return AVERROR_DEMUXER_NOT_FOUND;
    MemInput *m = av_mallocz(sizeof *m);
    if (!m)
        return AVERROR(ENOMEM);
    m->data = av_malloc(size ? size : 1);
    unsigned char *buf = av_malloc(4096);
    AVIOContext *pb = NULL;
    if (m->data && buf)
        pb = avio_alloc_context(buf, 4096, 0, m, mem_read, NULL, mem_seek);
    if (!pb) {
        av_free(buf);
        av_free(m->data);
        av_free(m);
        return AVERROR(ENOMEM);
    }
    if (size)
        memcpy(m->data, data, size);
    m->size = size;
    AVFormatContext *s = avformat_alloc_context();
    if (!s) {
        tern_ff_avio_mem_close(&pb);
        return AVERROR(ENOMEM);
    }
    s->pb = pb;
    s->flags |= AVFMT_FLAG_CUSTOM_IO;
    s->io_open = refuse_io_open;
    AVDictionary *o = NULL;
    av_dict_set(&o, "protocol_whitelist", "fd", 0);
    av_dict_set(&o, "format_whitelist", formats, 0);
    int r = avformat_open_input(&s, name, fmt, &o);
    av_dict_free(&o);
    if (r < 0) {
        tern_ff_avio_mem_close(&pb);
        return r;
    }
    *ps = s;
    *ppb = pb;
    return 0;
}

// Stream `i` when it is an attachment with data (a Matroska font): its bytes and its
// "filename" and "mimetype" tags (NULL when absent), all the context's. 0, else -1.
int tern_ff_attachment(const AVFormatContext *s, int i, const uint8_t **data, int *size,
                       const char **filename, const char **mimetype)
{
    if (i < 0 || (unsigned)i >= s->nb_streams)
        return -1;
    const AVStream *st = s->streams[i];
    const AVCodecParameters *par = st->codecpar;
    if (par->codec_type != AVMEDIA_TYPE_ATTACHMENT || !par->extradata || par->extradata_size <= 0)
        return -1;
    const AVDictionaryEntry *e = av_dict_get(st->metadata, "filename", NULL, 0);
    *filename = e ? e->value : NULL;
    e = av_dict_get(st->metadata, "mimetype", NULL, 0);
    *mimetype = e ? e->value : NULL;
    *data = par->extradata;
    *size = par->extradata_size;
    return 0;
}

// --- the spdif muxer's output ---

AVIOContext *tern_ff_avio_writer(void *opaque, int (*write)(void *, const uint8_t *, int), int size)
{
    unsigned char *buf = av_malloc(size);
    if (!buf)
        return NULL;
    AVIOContext *pb = avio_alloc_context(buf, size, 1, opaque, NULL, write, NULL);
    if (!pb)
        av_free(buf);
    return pb;
}

void tern_ff_avio_free(AVIOContext **pb)
{
    if (!pb || !*pb)
        return;
    av_freep(&(*pb)->buffer);
    avio_context_free(pb);
}

// One audio stream on the muxer with the demuxer's parameters (profile included, which the
// DTS-HD path reads) and a 1/rate time base.
int tern_ff_spdif_stream(AVFormatContext *oc, const AVCodecParameters *par)
{
    AVStream *st = avformat_new_stream(oc, NULL);
    if (!st)
        return AVERROR(ENOMEM);
    int r = avcodec_parameters_copy(st->codecpar, par);
    if (r < 0)
        return r;
    st->codecpar->codec_tag = 0;
    st->time_base = (AVRational){1, par->sample_rate > 0 ? par->sample_rate : 48000};
    return 0;
}

// --- decoded audio ---

// A decoded audio frame: its timing, sample format and channels in order. A frame whose
// layout says no order (UNSPEC) gets FFmpeg's default for its count, as swresample takes it.
void tern_ff_audio_info(const AVFrame *f, struct tern_ff_audio *o)
{
    memset(o, 0, sizeof(*o));
    o->pts = f->pts;
    o->best_effort = f->best_effort_timestamp;
    o->nb_samples = f->nb_samples;
    o->sample_rate = f->sample_rate;
    o->format = f->format;
    o->nb_channels = f->ch_layout.nb_channels;
    AVChannelLayout l = {0};
    if (f->ch_layout.order == AV_CHANNEL_ORDER_UNSPEC)
        av_channel_layout_default(&l, f->ch_layout.nb_channels);
    else if (av_channel_layout_copy(&l, &f->ch_layout) < 0)
        av_channel_layout_default(&l, f->ch_layout.nb_channels);
    for (int i = 0; i < l.nb_channels && i < 16; i++)
        o->chan[i] = av_channel_layout_channel_from_index(&l, i);
    av_channel_layout_uninit(&l);
}

// The key of the dictionary's `i`th entry (what avcodec_open2 left: options the decoder
// doesn't know), or NULL.
const char *tern_ff_dict_key(const AVDictionary *m, int i)
{
    const AVDictionaryEntry *e = NULL;
    while ((e = av_dict_iterate(m, e)))
        if (i-- == 0)
            return e->key;
    return NULL;
}

// The audio decoder's context before avcodec_open2: the stream's time base for packets
// (AAC and Opus priming and end trimming count in it, decode.c), and one thread.
int tern_ff_audio_decoder_setup(AVCodecContext *ctx, int tb_num, int tb_den)
{
    ctx->pkt_timebase = (AVRational){tb_num, tb_den};
    ctx->thread_count = 1;
    return 0;
}

// libswresample from `f`'s layout, format and rate to `out_channels` of interleaved S32 at
// `out_rate`, through `matrix` (out_channels rows of f's channel count, row-major: tern-core's
// pcm::Matrix) in float (a 24-bit sample survives the trip exactly). NULL on failure, *err set.
SwrContext *tern_ff_swr_new(const AVFrame *f, int out_rate, int out_channels,
                            const double *matrix, int *err)
{
    AVChannelLayout in = {0}, out = {0};
    SwrContext *s = NULL;
    int r;
    if (f->ch_layout.order == AV_CHANNEL_ORDER_UNSPEC)
        av_channel_layout_default(&in, f->ch_layout.nb_channels);
    else if ((r = av_channel_layout_copy(&in, &f->ch_layout)) < 0)
        goto fail;
    av_channel_layout_default(&out, out_channels);
    r = swr_alloc_set_opts2(&s, &out, AV_SAMPLE_FMT_S32, out_rate, &in, f->format,
                            f->sample_rate, 0, NULL);
    if (r < 0)
        goto fail;
    if ((r = av_opt_set_sample_fmt(s, "internal_sample_fmt", AV_SAMPLE_FMT_FLTP, 0)) < 0)
        goto fail;
    if ((r = swr_set_matrix(s, matrix, in.nb_channels)) < 0)
        goto fail;
    if ((r = swr_init(s)) < 0)
        goto fail;
    av_channel_layout_uninit(&in);
    av_channel_layout_uninit(&out);
    *err = 0;
    return s;
fail:
    swr_free(&s);
    av_channel_layout_uninit(&in);
    av_channel_layout_uninit(&out);
    *err = r;
    return NULL;
}

// At most how many frames converting `in_samples` more gives (the resampler's tail included).
int tern_ff_swr_out_samples(SwrContext *s, int in_samples) { return swr_get_out_samples(s, in_samples); }

// Converts `f`, a frame of the format, rate and layout `s` was made for (the caller checks),
// into `out`, room for `cap` frames; returns the frames written or an AVERROR.
int tern_ff_swr_convert(SwrContext *s, const AVFrame *f, uint8_t *out, int cap)
{
    uint8_t *o[1] = {out};
    return swr_convert(s, o, cap, (const uint8_t *const *)f->extended_data, f->nb_samples);
}

void tern_ff_swr_free(SwrContext **s) { swr_free(s); }

// --- subtitles ---

AVSubtitle *tern_ff_sub_alloc(void) { return av_mallocz(sizeof(AVSubtitle)); }

void tern_ff_sub_free(AVSubtitle **sub)
{
    if (*sub)
        avsubtitle_free(*sub);
    av_freep(sub);
}

// Decodes one packet into `sub` (what it held before is freed first), and describes it.
int tern_ff_sub_decode(AVCodecContext *ctx, AVSubtitle *sub, const AVPacket *pkt, int *got,
                       struct tern_ff_sub *o)
{
    avsubtitle_free(sub);
    int r = avcodec_decode_subtitle2(ctx, sub, got, pkt);
    memset(o, 0, sizeof(*o));
    if (r >= 0 && *got) {
        o->pts = sub->pts;
        o->start_ms = sub->start_display_time;
        o->end_ms = sub->end_display_time;
        o->num_rects = (int)sub->num_rects;
        o->width = ctx->width;
        o->height = ctx->height;
    }
    return r;
}

int tern_ff_sub_rect(const AVSubtitle *sub, int i, struct tern_ff_sub_rect *o)
{
    memset(o, 0, sizeof(*o));
    if (i < 0 || (unsigned)i >= sub->num_rects || !sub->rects[i])
        return -1;
    const AVSubtitleRect *r = sub->rects[i];
    o->type = r->type == SUBTITLE_BITMAP ? 1 : r->type == SUBTITLE_ASS ? 3 : 2;
    o->x = r->x;
    o->y = r->y;
    o->w = r->w;
    o->h = r->h;
    o->flags = r->flags & AV_SUBTITLE_FLAG_FORCED ? 1 : 0;
    if (r->type == SUBTITLE_BITMAP) {
        o->data = r->data[0];
        o->palette = (const uint32_t *)r->data[1];
        o->linesize = r->linesize[0];
        o->nb_colors = r->nb_colors;
    }
    o->ass = r->ass;
    return 0;
}

// The ASS header a text decoder made (its size: not every decoder ends it with a NUL).
const uint8_t *tern_ff_sub_header(const AVCodecContext *ctx, int *size)
{
    *size = ctx->subtitle_header ? ctx->subtitle_header_size : 0;
    return ctx->subtitle_header;
}
