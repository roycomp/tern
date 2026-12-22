// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

// Build glue for src/ff.rs (the library's FFmpeg binding), compiled by build.rs with the
// target's compiler against the sysroot's FFmpeg headers; no FFmpeg struct is declared in
// Rust, so none can drift from the real layout.
//
// - TLS: a connection to one of the library's hosts (port 443: src/tmdb/http.rs, HOSTS), or to the user's Radarr or Sonarr
//   (the port its URL names), through FFmpeg's `tls` protocol (OpenSSL in the
//   image): only `tls` and `tcp` allowed, the peer's certificate verified against the CA
//   bundle given and its name checked against the host (FFmpeg's defaults, set outright), a
//   timeout on every read and write and an interrupt callback for the whole exchange. The
//   HTTP above it is Rust's (src/tmdb/http.rs). The context is opened read-write and direct
//   (no buffer between writes and reads).
// - Pictures: one JPEG, PNG or WebP decoded from memory (no demuxer, no file), its size
//   limited, scaled by libswscale (area averaging, the frame's own range and colours) to RGBA
//   at the size the caller fits it to.

#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include <libavcodec/avcodec.h>
#include <libavformat/avio.h>
#include <libavformat/avformat.h>
#include <libavutil/dict.h>
#include <libavutil/error.h>
#include <libavutil/frame.h>
#include <libavutil/opt.h>
#include <libavutil/pixfmt.h>
#include <libswscale/swscale.h>

static void err_text(int ret, char *err, int errlen) {
    if (err && errlen > 0) {
        if (av_strerror(ret, err, (size_t)errlen) < 0)
            snprintf(err, (size_t)errlen, "error %d", ret);
    }
}

// --- TLS ---

int tern_tls_open(const char *host, int port, const char *ca_file, int64_t timeout_us,
                  int (*interrupt)(void *), void *opaque, AVIOContext **out,
                  char *err, int errlen) {
    char url[300];
    AVDictionary *opts = NULL;
    AVIOInterruptCB cb = { interrupt, opaque };
    char timeout[32];
    int ret;

    *out = NULL;
    if (port <= 0 || port > 65535)
        return AVERROR(EINVAL);
    // an IPv6 address in brackets, as a URL has it
    if (snprintf(url, sizeof url, strchr(host, ':') ? "tls://[%s]:%d" : "tls://%s:%d",
                 host, port) >= (int)sizeof url)
        return AVERROR(EINVAL);
    snprintf(timeout, sizeof timeout, "%lld", (long long)timeout_us);
    av_dict_set(&opts, "protocol_whitelist", "tls,tcp", 0);
    av_dict_set(&opts, "tls_verify", "1", 0);
    av_dict_set(&opts, "verifyhost", host, 0);
    if (ca_file && *ca_file)
        av_dict_set(&opts, "ca_file", ca_file, 0);
    av_dict_set(&opts, "rw_timeout", timeout, 0);
    av_dict_set(&opts, "timeout", timeout, 0);
    ret = avio_open2(out, url, AVIO_FLAG_READ_WRITE | AVIO_FLAG_DIRECT, &cb, &opts);
    av_dict_free(&opts);
    if (ret < 0) {
        err_text(ret, err, errlen);
        *out = NULL;
    }
    return ret;
}

int tern_tls_write(AVIOContext *io, const uint8_t *buf, int len) {
    avio_write(io, buf, len);
    avio_flush(io);
    return io->error;
}

// at most len bytes, as they come; 0 at the end, < 0 on an error
int tern_tls_read(AVIOContext *io, uint8_t *buf, int len) {
    int n = avio_read_partial(io, buf, len);
    if (n == AVERROR_EOF)
        return 0;
    return n;
}

void tern_tls_close(AVIOContext **io) {
    avio_closep(io);
}

void tern_tls_error(int ret, char *err, int errlen) {
    err_text(ret, err, errlen);
}

int tern_net_init(void) {
    return avformat_network_init();
}

// --- pictures ---

struct tern_pic {
    AVFrame *frame;
    const uint8_t *data;
    int linesize;
    int width;
    int height;
};

// w by h fitted into max_w by max_h (0: no limit), its aspect kept, never larger (the same
// rule as src/pictures.rs `fit`)
static void fit(int w, int h, int max_w, int max_h, int *ow, int *oh) {
    int64_t mw = max_w <= 0 || max_w > w ? w : max_w;
    int64_t mh = max_h <= 0 || max_h > h ? h : max_h;
    int64_t sw, sh;
    if (mw * h <= mh * w) {
        sw = mw;
        sh = (int64_t)h * mw / w;
    } else {
        sw = (int64_t)w * mh / h;
        sh = mh;
    }
    *ow = sw < 1 ? 1 : (int)sw;
    *oh = sh < 1 ? 1 : (int)sh;
}

int tern_pic_decode(const uint8_t *bytes, int len, const char *codec_name, int max_w,
                    int max_h, int max_side, struct tern_pic *out, char *err, int errlen) {
    const AVCodec *codec = avcodec_find_decoder_by_name(codec_name);
    AVCodecContext *ctx = NULL;
    AVPacket *pkt = NULL;
    AVFrame *frame = NULL, *dst = NULL;
    SwsContext *sws = NULL;
    int ret, w, h, dw, dh;

    memset(out, 0, sizeof *out);
    if (!codec) {
        ret = AVERROR_DECODER_NOT_FOUND;
        goto end;
    }
    ctx = avcodec_alloc_context3(codec);
    pkt = av_packet_alloc();
    frame = av_frame_alloc();
    dst = av_frame_alloc();
    sws = sws_alloc_context();
    if (!ctx || !pkt || !frame || !dst || !sws) {
        ret = AVERROR(ENOMEM);
        goto end;
    }
    ctx->thread_count = 1;
    ctx->max_pixels = (int64_t)max_side * max_side;
    if ((ret = avcodec_open2(ctx, codec, NULL)) < 0)
        goto end;
    if ((ret = av_new_packet(pkt, len)) < 0)
        goto end;
    memcpy(pkt->data, bytes, (size_t)len);
    if ((ret = avcodec_send_packet(ctx, pkt)) < 0)
        goto end;
    avcodec_send_packet(ctx, NULL);
    if ((ret = avcodec_receive_frame(ctx, frame)) < 0)
        goto end;
    w = frame->width;
    h = frame->height;
    if (w <= 0 || h <= 0 || w > max_side || h > max_side) {
        ret = AVERROR_INVALIDDATA;
        goto end;
    }
    fit(w, h, max_w, max_h, &dw, &dh);
    sws->flags = SWS_AREA;
    dst->width = dw;
    dst->height = dh;
    dst->format = AV_PIX_FMT_RGBA;
    if ((ret = sws_scale_frame(sws, dst, frame)) < 0)
        goto end;
    if (dst->width != dw || dst->height != dh || !dst->data[0] || dst->linesize[0] < dw * 4) {
        ret = AVERROR_BUG;
        goto end;
    }
    out->frame = dst;
    out->data = dst->data[0];
    out->linesize = dst->linesize[0];
    out->width = dw;
    out->height = dh;
    dst = NULL;
    ret = 0;
end:
    if (ret < 0)
        err_text(ret, err, errlen);
    sws_free_context(&sws);
    av_frame_free(&dst);
    av_frame_free(&frame);
    av_packet_free(&pkt);
    avcodec_free_context(&ctx);
    return ret;
}

void tern_pic_free(struct tern_pic *p) {
    av_frame_free(&p->frame);
    p->data = NULL;
}
