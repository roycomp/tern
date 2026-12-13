// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

// Build glue, no code: src/drm.rs declares libdrm's structs and the kernel's DRM constants by
// hand; build.rs compiles this file with the target's compiler against the sysroot's headers,
// so a layout or value that differs stops the build. The numbers here are the ones src/drm.rs
// asserts on its side (const assertions), so both sides meet in the same literals.

#include <stddef.h>
#include <stdint.h>
#include <xf86drm.h>
#include <xf86drmMode.h>
#include <drm_fourcc.h>
#include <linux/dma-buf.h>
#include <linux/dma-heap.h>

#define SAME(a, b) _Static_assert((a) == (b), #a " is not " #b)

// libdrm's structs (xf86drm.h, xf86drmMode.h)
SAME(sizeof(drmModeModeInfo), 68);
SAME(offsetof(drmModeModeInfo, vscan), 22);
SAME(offsetof(drmModeModeInfo, vrefresh), 24);
SAME(offsetof(drmModeModeInfo, type), 32);
SAME(offsetof(drmModeModeInfo, name), 36);
SAME(sizeof(struct drm_mode_modeinfo), 68);

SAME(sizeof(drmModeConnector), 88);
SAME(offsetof(drmModeConnector, connection), 16);
SAME(offsetof(drmModeConnector, subpixel), 28);
SAME(offsetof(drmModeConnector, count_modes), 32);
SAME(offsetof(drmModeConnector, modes), 40);
SAME(offsetof(drmModeConnector, count_props), 48);
SAME(offsetof(drmModeConnector, props), 56);
SAME(offsetof(drmModeConnector, prop_values), 64);
SAME(offsetof(drmModeConnector, count_encoders), 72);
SAME(offsetof(drmModeConnector, encoders), 80);
SAME(sizeof(drmModeConnection), 4);

SAME(sizeof(drmModeEncoder), 20);
SAME(offsetof(drmModeEncoder, crtc_id), 8);
SAME(offsetof(drmModeEncoder, possible_crtcs), 12);

SAME(sizeof(drmModeCrtc), 100);
SAME(offsetof(drmModeCrtc, mode_valid), 24);
SAME(offsetof(drmModeCrtc, mode), 28);
SAME(offsetof(drmModeCrtc, gamma_size), 96);

SAME(sizeof(drmModePlane), 56);
SAME(offsetof(drmModePlane, formats), 8);
SAME(offsetof(drmModePlane, plane_id), 16);
SAME(offsetof(drmModePlane, crtc_id), 20);
SAME(offsetof(drmModePlane, fb_id), 24);
SAME(offsetof(drmModePlane, possible_crtcs), 44);
SAME(offsetof(drmModePlane, gamma_size), 48);

SAME(sizeof(drmModePlaneRes), 16);
SAME(offsetof(drmModePlaneRes, planes), 8);

SAME(sizeof(drmModeObjectProperties), 24);
SAME(offsetof(drmModeObjectProperties, props), 8);
SAME(offsetof(drmModeObjectProperties, prop_values), 16);

SAME(sizeof(drmModePropertyRes), 88);
SAME(offsetof(drmModePropertyRes, name), 8);
SAME(offsetof(drmModePropertyRes, count_values), 40);
SAME(offsetof(drmModePropertyRes, values), 48);
SAME(offsetof(drmModePropertyRes, count_enums), 56);
SAME(offsetof(drmModePropertyRes, enums), 64);
SAME(offsetof(drmModePropertyRes, count_blobs), 72);
SAME(offsetof(drmModePropertyRes, blob_ids), 80);
SAME(sizeof(struct drm_mode_property_enum), 40);
SAME(offsetof(struct drm_mode_property_enum, name), 8);

SAME(sizeof(drmModePropertyBlobRes), 16);
SAME(offsetof(drmModePropertyBlobRes, data), 8);

SAME(sizeof(drmModeRes), 80);
SAME(offsetof(drmModeRes, crtcs), 24);
SAME(offsetof(drmModeRes, count_connectors), 32);
SAME(offsetof(drmModeRes, connectors), 40);
SAME(offsetof(drmModeRes, encoders), 56);
SAME(offsetof(drmModeRes, max_height), 76);

SAME(sizeof(drmVersion), 56);
SAME(offsetof(drmVersion, name_len), 12);
SAME(offsetof(drmVersion, name), 16);
SAME(offsetof(drmVersion, desc), 48);

// the kernel's uapi values (drm.h, drm_mode.h, drm_fourcc.h)
SAME(DRM_CLIENT_CAP_UNIVERSAL_PLANES, 2);
SAME(DRM_CLIENT_CAP_ATOMIC, 3);
SAME(DRM_CAP_TIMESTAMP_MONOTONIC, 0x6);
SAME(DRM_CAP_ADDFB2_MODIFIERS, 0x10);
SAME(DRM_MODE_PAGE_FLIP_EVENT, 0x01);
SAME(DRM_MODE_ATOMIC_TEST_ONLY, 0x0100);
SAME(DRM_MODE_ATOMIC_NONBLOCK, 0x0200);
SAME(DRM_MODE_ATOMIC_ALLOW_MODESET, 0x0400);
SAME(DRM_MODE_FB_MODIFIERS, 2);
SAME(DRM_MODE_PROP_RANGE, 1 << 1);
SAME(DRM_MODE_PROP_IMMUTABLE, 1 << 2);
SAME(DRM_MODE_PROP_ENUM, 1 << 3);
SAME(DRM_MODE_PROP_BLOB, 1 << 4);
SAME(DRM_MODE_PROP_BITMASK, 1 << 5);
SAME(DRM_MODE_PROP_EXTENDED_TYPE, 0x0000ffc0);
SAME(DRM_MODE_PROP_OBJECT, 1 << 6);
SAME(DRM_MODE_PROP_SIGNED_RANGE, 2 << 6);
SAME(DRM_MODE_OBJECT_CRTC, 0xcccccccc);
SAME(DRM_MODE_OBJECT_CONNECTOR, 0xc0c0c0c0);
SAME(DRM_MODE_OBJECT_PLANE, 0xeeeeeeee);
SAME(DRM_MODE_CONNECTED, 1);
SAME(DRM_MODE_DISCONNECTED, 2);
SAME(DRM_MODE_CONNECTOR_HDMIA, 11);
SAME(DRM_CRTC_SEQUENCE_RELATIVE, 1);
SAME(DRM_CRTC_SEQUENCE_NEXT_ON_MISS, 2);
SAME(DRM_MODE_FLAG_INTERLACE, 1 << 4);
SAME(DRM_MODE_FLAG_DBLSCAN, 1 << 5);
SAME(DRM_MODE_TYPE_PREFERRED, 1 << 3);

// events (src/device.rs parses them by hand)
SAME(DRM_EVENT_VBLANK, 0x01);
SAME(DRM_EVENT_FLIP_COMPLETE, 0x02);
SAME(DRM_EVENT_CRTC_SEQUENCE, 0x03);
SAME(sizeof(struct drm_event_vblank), 32);
SAME(offsetof(struct drm_event_vblank, tv_sec), 16);
SAME(offsetof(struct drm_event_vblank, tv_usec), 20);
SAME(offsetof(struct drm_event_vblank, sequence), 24);
SAME(offsetof(struct drm_event_vblank, crtc_id), 28);
SAME(sizeof(struct drm_event_crtc_sequence), 32);
SAME(offsetof(struct drm_event_crtc_sequence, time_ns), 16);
SAME(offsetof(struct drm_event_crtc_sequence, sequence), 24);

// HDR_OUTPUT_METADATA (tern-core's hdr.rs builds it by hand)
SAME(sizeof(struct hdr_output_metadata), 32);
SAME(offsetof(struct hdr_output_metadata, hdmi_metadata_type1), 4);
SAME(offsetof(struct hdr_output_metadata, hdmi_metadata_type1.display_primaries), 6);
SAME(offsetof(struct hdr_output_metadata, hdmi_metadata_type1.white_point), 18);
SAME(offsetof(struct hdr_output_metadata, hdmi_metadata_type1.max_display_mastering_luminance), 22);
SAME(offsetof(struct hdr_output_metadata, hdmi_metadata_type1.min_display_mastering_luminance), 24);
SAME(offsetof(struct hdr_output_metadata, hdmi_metadata_type1.max_cll), 26);
SAME(offsetof(struct hdr_output_metadata, hdmi_metadata_type1.max_fall), 28);

// IN_FORMATS (formats.rs parses it by hand)
SAME(sizeof(struct drm_format_modifier_blob), 24);
SAME(offsetof(struct drm_format_modifier_blob, count_formats), 8);
SAME(offsetof(struct drm_format_modifier_blob, formats_offset), 12);
SAME(offsetof(struct drm_format_modifier_blob, count_modifiers), 16);
SAME(offsetof(struct drm_format_modifier_blob, modifiers_offset), 20);
SAME(sizeof(struct drm_format_modifier), 24);
SAME(offsetof(struct drm_format_modifier, offset), 8);
SAME(offsetof(struct drm_format_modifier, modifier), 16);

// formats and modifiers (formats.rs)
SAME(DRM_FORMAT_NV12, 0x3231564e);
SAME(DRM_FORMAT_P030, 0x30333050);
SAME(DRM_FORMAT_ARGB8888, 0x34325241);
SAME(DRM_FORMAT_XRGB8888, 0x34325258);
// the software frames' formats (src/formats.rs)
SAME(DRM_FORMAT_YUV420, 0x32315559);
SAME(DRM_FORMAT_YUV422, 0x36315559);
SAME(DRM_FORMAT_YUV444, 0x34325559);
SAME(DRM_FORMAT_NV16, 0x3631564e);
SAME(DRM_FORMAT_P010, 0x30313050);
SAME(DRM_FORMAT_S010, 0x30313053);
SAME(DRM_FORMAT_S012, 0x32313053);
// DMA heaps and dma-buf syncs (src/sys.rs)
SAME(sizeof(struct dma_heap_allocation_data), 24);
SAME(DMA_HEAP_IOCTL_ALLOC, 0xc0184800);
SAME(DMA_BUF_IOCTL_SYNC, 0x40086200);
SAME(DMA_BUF_SYNC_WRITE, 2);
SAME(DMA_BUF_SYNC_START, 0);
SAME(DMA_BUF_SYNC_END, 4);
SAME(DRM_FORMAT_MOD_LINEAR, 0);
SAME(DRM_FORMAT_MOD_BROADCOM_SAND128, 0x0700000000000004ULL);
SAME(DRM_FORMAT_MOD_BROADCOM_SAND128_COL_HEIGHT(1088), 0x0700000000044004ULL);
SAME(fourcc_mod_broadcom_mod(DRM_FORMAT_MOD_BROADCOM_SAND128_COL_HEIGHT(2192)), DRM_FORMAT_MOD_BROADCOM_SAND128);

// The functions src/drm.rs declares by hand, in the types it gives them (c_int is int, u32
// uint32_t, u64 uint64_t, usize size_t, its structs the ones checked above): a header whose
// prototype differs makes the pointer assignment an error.
#define PROTO(f, type) static __typeof__(type) const proto_##f __attribute__((unused)) = f
PROTO(drmGetVersion, drmVersion *(*)(int));
PROTO(drmFreeVersion, void (*)(drmVersion *));
PROTO(drmGetCap, int (*)(int, uint64_t, uint64_t *));
PROTO(drmSetClientCap, int (*)(int, uint64_t, uint64_t));
PROTO(drmSetMaster, int (*)(int));
PROTO(drmDropMaster, int (*)(int));
PROTO(drmModeGetResources, drmModeRes *(*)(int));
PROTO(drmModeFreeResources, void (*)(drmModeRes *));
PROTO(drmModeGetConnector, drmModeConnector *(*)(int, uint32_t));
PROTO(drmModeFreeConnector, void (*)(drmModeConnector *));
PROTO(drmModeGetEncoder, drmModeEncoder *(*)(int, uint32_t));
PROTO(drmModeFreeEncoder, void (*)(drmModeEncoder *));
PROTO(drmModeGetCrtc, drmModeCrtc *(*)(int, uint32_t));
PROTO(drmModeFreeCrtc, void (*)(drmModeCrtc *));
PROTO(drmModeGetPlaneResources, drmModePlaneRes *(*)(int));
PROTO(drmModeFreePlaneResources, void (*)(drmModePlaneRes *));
PROTO(drmModeGetPlane, drmModePlane *(*)(int, uint32_t));
PROTO(drmModeFreePlane, void (*)(drmModePlane *));
PROTO(drmModeObjectGetProperties, drmModeObjectProperties *(*)(int, uint32_t, uint32_t));
PROTO(drmModeFreeObjectProperties, void (*)(drmModeObjectProperties *));
PROTO(drmModeGetProperty, drmModePropertyRes *(*)(int, uint32_t));
PROTO(drmModeFreeProperty, void (*)(drmModePropertyRes *));
PROTO(drmModeGetPropertyBlob, drmModePropertyBlobRes *(*)(int, uint32_t));
PROTO(drmModeFreePropertyBlob, void (*)(drmModePropertyBlobRes *));
PROTO(drmModeCreatePropertyBlob, int (*)(int, const void *, size_t, uint32_t *));
PROTO(drmModeDestroyPropertyBlob, int (*)(int, uint32_t));
PROTO(drmModeAtomicAlloc, drmModeAtomicReq *(*)(void));
PROTO(drmModeAtomicFree, void (*)(drmModeAtomicReq *));
PROTO(drmModeAtomicAddProperty, int (*)(drmModeAtomicReq *, uint32_t, uint32_t, uint64_t));
PROTO(drmModeAtomicCommit, int (*)(int, drmModeAtomicReq *, uint32_t, void *));
PROTO(drmPrimeFDToHandle, int (*)(int, int, uint32_t *));
PROTO(drmCloseBufferHandle, int (*)(int, uint32_t));
PROTO(drmModeAddFB2WithModifiers,
      int (*)(int, uint32_t, uint32_t, uint32_t, const uint32_t *, const uint32_t *,
              const uint32_t *, const uint64_t *, uint32_t *, uint32_t));
PROTO(drmModeRmFB, int (*)(int, uint32_t));
PROTO(drmModeCloseFB, int (*)(int, uint32_t));
PROTO(drmModeCreateDumbBuffer,
      int (*)(int, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t *, uint32_t *, uint64_t *));
PROTO(drmModeDestroyDumbBuffer, int (*)(int, uint32_t));
PROTO(drmModeMapDumbBuffer, int (*)(int, uint32_t, uint64_t *));
PROTO(drmCrtcQueueSequence, int (*)(int, uint32_t, uint32_t, uint64_t, uint64_t *, uint64_t));
