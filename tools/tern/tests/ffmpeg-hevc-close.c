// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
//
// Run by test-ffmpeg-hevc-close.sh.
// Closes a "decoder" while frames are still being decoded, as ff_v4l2_request_uninit() and
// mediabufs_ctl_delete() do, with the library's own functions; counts dma-bufs left open.
#define _GNU_SOURCE
#include "v4l2_req_media.c"
#include <stdio.h>
void av_log(void *avcl, int level, const char *fmt, ...) { (void)avcl; (void)level; (void)fmt; }
static int open_fd(int fd) { return fcntl(fd, F_GETFD) != -1; }
struct job { struct mediabufs_ctl *mbc; int n; };
static void *hw(void *v) {          // the poll callback: each frame comes back, in order
    struct job *j = v;
    for (int i = 0; i < j->n; i++) {
        usleep(300);
        struct qent_base *be = queue_find_extract_index(j->mbc->dst, i);
        be->status = QENT_DONE;
        qe_dst_done(base_to_dst(be));
    }
    return NULL;
}
static int run(int inflight, int frame_first) {
    struct mediabufs_ctl *mbc = calloc(1, sizeof *mbc);
    struct qent_dst *f[8]; int fds[8], left = 0; pthread_t t;
    mbc->dst = queue_new(-1);
    mbc->this_wlm = ff_weak_link_new(mbc);
    for (int i = 0; i < inflight; i++) {
        int m = memfd_create("frame", 0);
        if (ftruncate(m, 4096)) abort();
        f[i] = qe_dst_new(mbc->this_wlm, MEDIABUFS_MEMORY_MMAP);
        f[i]->base.index = i;
        f[i]->base.dh[0] = dmabuf_import(m, 4096);
        close(m);
        fds[i] = dmabuf_fd(f[i]->base.dh[0]);
        qe_dst_waiting(f[i]); qent_dst_ref(f[i]); queue_put_inuse(mbc->dst, &f[i]->base);
    }
    struct job j = { mbc, inflight };
    pthread_create(&t, NULL, hw, &j);
    queue_dst_wait_no_waiting(mbc->dst);             // uninit: wait for processing to finish
    pthread_join(t, NULL);
    if (frame_first) for (int i = 0; i < inflight; i++) qent_dst_unref(&f[i]);
    ff_weak_link_break(&mbc->this_wlm);              // mediabufs_ctl_delete
    bq_free_all_free_dst(mbc->dst);
    queue_delete(mbc->dst); free(mbc);
    if (!frame_first) for (int i = 0; i < inflight; i++) qent_dst_unref(&f[i]); // screen's frame
    for (int i = 0; i < inflight; i++) if (open_fd(fds[i])) { left++; close(fds[i]); }
    return left;
}
int main(void) {
    int total = 0;
    for (int order = 0; order < 2; order++) for (int n = 0; n <= 4; n++) {
        int left = 0; for (int k = 0; k < 200; k++) left += run(n, order);
        printf("  %d in flight, frames released %s the close: %d closes, %d buffers left\n", n, order ? "before" : "after", 200, left);
        total += left;
    }
    return total != 0;
}
