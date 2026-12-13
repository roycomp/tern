// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

// Build glue for src/ass.rs, compiled by build.rs with the target's compiler against the
// sysroot's libass headers: libass's structs (ASS_Image) are read here only, into the
// fixed-width struct below, which src/ass.rs mirrors and checks by size.
//
// - A library and renderer pair (TernAss) with fonts given directly: the default font by
//   path and the file's fonts from memory, no font provider (ASS_FONTPROVIDER_NONE: no
//   fontconfig scan, no cache written).
// - libass's messages: warnings and errors to stderr, at most 20 a track (counted again for
//   each new track, so every file's warnings reach the journal; no flood within one).
// - A track from a header, events as Matroska gives them (ass_process_chunk), the layout,
//   rendering, and the images walked one by one.

#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#include <ass/ass.h>

typedef struct TernAss {
    ASS_Library *lib;
    ASS_Renderer *r;
    int said;
    const char *font;
    const char *family;
} TernAss;

// One image as src/ass.rs reads it.
typedef struct TernAssImage {
    int32_t w, h, stride, x, y;
    uint32_t color;
    const uint8_t *bitmap;
} TernAssImage;

size_t tern_ass_image_size(void) { return sizeof(TernAssImage); }

static void message(int level, const char *fmt, va_list va, void *data)
{
    TernAss *t = data;
    // 0 fatal, 1 error, 2 warning; the rest is information. `said` is reset by tern_ass_track
    // (libass calls this on the thread that drives the library: the text thread)
    if (level > 2 || !t || t->said >= 20)
        return;
    char line[512];
    vsnprintf(line, sizeof line, fmt, va);
    t->said++;
    fprintf(stderr, "libass: %s%s\n", line, t->said == 20 ? " (no more said)" : "");
}

static int renderer(TernAss *t)
{
    t->r = ass_renderer_init(t->lib);
    if (!t->r)
        return -1;
    ass_set_fonts(t->r, t->font, t->family, ASS_FONTPROVIDER_NONE, NULL, 0);
    // glyphs and bitmaps cached for moving text; libass's defaults hold more than needed
    ass_set_cache_limits(t->r, 4096, 48);
    return 0;
}

// A library and renderer with `font` (a path) as the default for every family, named
// `family`. Both strings must outlive it. NULL on failure.
TernAss *tern_ass_new(const char *font, const char *family)
{
    TernAss *t = calloc(1, sizeof *t);
    if (!t)
        return NULL;
    t->font = font;
    t->family = family;
    t->lib = ass_library_init();
    if (!t->lib) {
        free(t);
        return NULL;
    }
    ass_set_message_cb(t->lib, message, t);
    ass_set_extract_fonts(t->lib, 0);
    if (renderer(t) < 0) {
        ass_library_done(t->lib);
        free(t);
        return NULL;
    }
    return t;
}

void tern_ass_free(TernAss *t)
{
    if (!t)
        return;
    if (t->r)
        ass_renderer_done(t->r);
    ass_library_done(t->lib);
    free(t);
}

// The file's fonts (libass copies them): the renderer is made again, as libass reads memory
// fonts when its fonts are set and clears them only with no renderer or track alive (every
// track must be freed first). 0, else -1 (no renderer).
int tern_ass_set_fonts(TernAss *t, int n, const char *const *names, const char *const *data,
                       const int *sizes)
{
    if (t->r) {
        ass_renderer_done(t->r);
        t->r = NULL;
    }
    ass_clear_fonts(t->lib);
    for (int i = 0; i < n; i++)
        ass_add_font(t->lib, names[i], data[i], sizes[i]);
    return renderer(t);
}

ASS_Track *tern_ass_track(TernAss *t, const char *header, int size)
{
    t->said = 0;
    ASS_Track *tr = ass_new_track(t->lib);
    if (!tr)
        return NULL;
    if (size > 0)
        ass_process_codec_private(tr, header, size);
    // FFmpeg's decoders number events from 0 again after a flush; Tern forgets them at each
    // seek itself, so libass's duplicate check by ReadOrder would only drop good events
    ass_set_check_readorder(tr, 0);
    return tr;
}

void tern_ass_free_track(ASS_Track *tr) { ass_free_track(tr); }

void tern_ass_event(ASS_Track *tr, const char *data, int size, long long start_ms,
                    long long duration_ms)
{
    ass_process_chunk(tr, data, size, start_ms, duration_ms);
}

void tern_ass_prune(ASS_Track *tr, long long before_ms) { ass_prune_events(tr, before_ms); }

void tern_ass_flush(ASS_Track *tr) { ass_flush_events(tr); }

// The screen (frame), the bars around the picture (margins), the video's pixels (storage)
// and its pixel aspect; `use_margins`: events may sit in the bars.
void tern_ass_layout(TernAss *t, int w, int h, int top, int bottom, int left, int right,
                     int storage_w, int storage_h, double par, int use_margins)
{
    ass_set_frame_size(t->r, w, h);
    ass_set_margins(t->r, top, bottom, left, right);
    ass_set_use_margins(t->r, use_margins);
    ass_set_storage_size(t->r, storage_w, storage_h);
    ass_set_pixel_aspect(t->r, par);
}

// The images at `now_ms`, *changed as libass's detect_change; valid until the next render.
const ASS_Image *tern_ass_render(TernAss *t, ASS_Track *tr, long long now_ms, int *changed)
{
    *changed = 0;
    return ass_render_frame(t->r, tr, now_ms, changed);
}

// One image's fields, and the next image (NULL after the last).
void tern_ass_image(const ASS_Image *img, TernAssImage *out, const ASS_Image **next)
{
    out->w = img->w;
    out->h = img->h;
    out->stride = img->stride;
    out->x = img->dst_x;
    out->y = img->dst_y;
    out->color = img->color;
    out->bitmap = img->bitmap;
    *next = img->next;
}
