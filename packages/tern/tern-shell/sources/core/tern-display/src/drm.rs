// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Binding module: libdrm (`xf86drm.h`, `xf86drmMode.h`), declared by hand and checked against
//! the sysroot's headers at build time (csrc/drm_layout.c holds the same sizes and offsets as
//! the const assertions below). Built for the Pi only (`cfg(tern_hw)`). Everything outside
//! this file uses [`DrmDevice`] through the safe `Device` trait.

use std::ffi::{c_char, c_int, c_void};
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::mem::{offset_of, size_of};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tern_core::mode::ModeTiming;
use tern_core::settings::Settings;

use crate::ddc::Ddc;
use crate::device::*;
use crate::display::DisplayError;
use crate::formats::{self, FormatModifiers};
use crate::sys;

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("display: {}", format!($($arg)*)) };
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DrmModeModeInfo {
    clock: u32,
    hdisplay: u16,
    hsync_start: u16,
    hsync_end: u16,
    htotal: u16,
    hskew: u16,
    vdisplay: u16,
    vsync_start: u16,
    vsync_end: u16,
    vtotal: u16,
    vscan: u16,
    vrefresh: u32,
    flags: u32,
    type_: u32,
    name: [c_char; 32],
}

#[repr(C)]
struct DrmModeConnector {
    connector_id: u32,
    encoder_id: u32,
    connector_type: u32,
    connector_type_id: u32,
    connection: c_int,
    mm_width: u32,
    mm_height: u32,
    subpixel: c_int,
    count_modes: c_int,
    modes: *mut DrmModeModeInfo,
    count_props: c_int,
    props: *mut u32,
    prop_values: *mut u64,
    count_encoders: c_int,
    encoders: *mut u32,
}

#[repr(C)]
struct DrmModeEncoder {
    encoder_id: u32,
    encoder_type: u32,
    crtc_id: u32,
    possible_crtcs: u32,
    possible_clones: u32,
}

#[repr(C)]
struct DrmModeCrtc {
    crtc_id: u32,
    buffer_id: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    mode_valid: c_int,
    mode: DrmModeModeInfo,
    gamma_size: c_int,
}

#[repr(C)]
struct DrmModePlane {
    count_formats: u32,
    formats: *mut u32,
    plane_id: u32,
    crtc_id: u32,
    fb_id: u32,
    crtc_x: u32,
    crtc_y: u32,
    x: u32,
    y: u32,
    possible_crtcs: u32,
    gamma_size: u32,
}

#[repr(C)]
struct DrmModePlaneRes {
    count_planes: u32,
    planes: *mut u32,
}

#[repr(C)]
struct DrmModeObjectProperties {
    count_props: u32,
    props: *mut u32,
    prop_values: *mut u64,
}

#[repr(C)]
struct DrmModePropertyEnum {
    value: u64,
    name: [c_char; 32],
}

#[repr(C)]
struct DrmModePropertyRes {
    prop_id: u32,
    flags: u32,
    name: [c_char; 32],
    count_values: c_int,
    values: *mut u64,
    count_enums: c_int,
    enums: *mut DrmModePropertyEnum,
    count_blobs: c_int,
    blob_ids: *mut u32,
}

#[repr(C)]
struct DrmModePropertyBlobRes {
    id: u32,
    length: u32,
    data: *mut c_void,
}

#[repr(C)]
struct DrmModeRes {
    count_fbs: c_int,
    fbs: *mut u32,
    count_crtcs: c_int,
    crtcs: *mut u32,
    count_connectors: c_int,
    connectors: *mut u32,
    count_encoders: c_int,
    encoders: *mut u32,
    min_width: u32,
    max_width: u32,
    min_height: u32,
    max_height: u32,
}

#[repr(C)]
struct DrmVersion {
    version_major: c_int,
    version_minor: c_int,
    version_patchlevel: c_int,
    name_len: c_int,
    name: *mut c_char,
    date_len: c_int,
    date: *mut c_char,
    desc_len: c_int,
    desc: *mut c_char,
}

#[repr(C)]
struct DrmModeAtomicReq {
    _opaque: [u8; 0],
}

// the same numbers as csrc/drm_layout.c, which checks them against the headers
const _: () = {
    assert!(size_of::<DrmModeModeInfo>() == 68);
    assert!(offset_of!(DrmModeModeInfo, vscan) == 22);
    assert!(offset_of!(DrmModeModeInfo, vrefresh) == 24);
    assert!(offset_of!(DrmModeModeInfo, type_) == 32);
    assert!(offset_of!(DrmModeModeInfo, name) == 36);
    assert!(size_of::<DrmModeConnector>() == 88);
    assert!(offset_of!(DrmModeConnector, connection) == 16);
    assert!(offset_of!(DrmModeConnector, subpixel) == 28);
    assert!(offset_of!(DrmModeConnector, count_modes) == 32);
    assert!(offset_of!(DrmModeConnector, modes) == 40);
    assert!(offset_of!(DrmModeConnector, count_props) == 48);
    assert!(offset_of!(DrmModeConnector, props) == 56);
    assert!(offset_of!(DrmModeConnector, prop_values) == 64);
    assert!(offset_of!(DrmModeConnector, count_encoders) == 72);
    assert!(offset_of!(DrmModeConnector, encoders) == 80);
    assert!(size_of::<DrmModeEncoder>() == 20);
    assert!(offset_of!(DrmModeEncoder, crtc_id) == 8);
    assert!(offset_of!(DrmModeEncoder, possible_crtcs) == 12);
    assert!(size_of::<DrmModeCrtc>() == 100);
    assert!(offset_of!(DrmModeCrtc, mode_valid) == 24);
    assert!(offset_of!(DrmModeCrtc, mode) == 28);
    assert!(offset_of!(DrmModeCrtc, gamma_size) == 96);
    assert!(size_of::<DrmModePlane>() == 56);
    assert!(offset_of!(DrmModePlane, formats) == 8);
    assert!(offset_of!(DrmModePlane, plane_id) == 16);
    assert!(offset_of!(DrmModePlane, crtc_id) == 20);
    assert!(offset_of!(DrmModePlane, fb_id) == 24);
    assert!(offset_of!(DrmModePlane, possible_crtcs) == 44);
    assert!(offset_of!(DrmModePlane, gamma_size) == 48);
    assert!(size_of::<DrmModePlaneRes>() == 16);
    assert!(size_of::<DrmModeObjectProperties>() == 24);
    assert!(offset_of!(DrmModeObjectProperties, prop_values) == 16);
    assert!(size_of::<DrmModePropertyRes>() == 88);
    assert!(offset_of!(DrmModePropertyRes, name) == 8);
    assert!(offset_of!(DrmModePropertyRes, count_values) == 40);
    assert!(offset_of!(DrmModePropertyRes, values) == 48);
    assert!(offset_of!(DrmModePropertyRes, count_enums) == 56);
    assert!(offset_of!(DrmModePropertyRes, enums) == 64);
    assert!(offset_of!(DrmModePropertyRes, count_blobs) == 72);
    assert!(offset_of!(DrmModePropertyRes, blob_ids) == 80);
    assert!(size_of::<DrmModePropertyEnum>() == 40);
    assert!(size_of::<DrmModePropertyBlobRes>() == 16);
    assert!(offset_of!(DrmModePropertyBlobRes, data) == 8);
    assert!(size_of::<DrmModeRes>() == 80);
    assert!(offset_of!(DrmModeRes, crtcs) == 24);
    assert!(offset_of!(DrmModeRes, count_connectors) == 32);
    assert!(offset_of!(DrmModeRes, connectors) == 40);
    assert!(offset_of!(DrmModeRes, encoders) == 56);
    assert!(offset_of!(DrmModeRes, max_height) == 76);
    assert!(size_of::<DrmVersion>() == 56);
    assert!(offset_of!(DrmVersion, name_len) == 12);
    assert!(offset_of!(DrmVersion, name) == 16);
    assert!(offset_of!(DrmVersion, desc) == 48);
};

const CLIENT_CAP_UNIVERSAL_PLANES: u64 = 2;
const CLIENT_CAP_ATOMIC: u64 = 3;
const CAP_TIMESTAMP_MONOTONIC: u64 = 0x6;
const CAP_ADDFB2_MODIFIERS: u64 = 0x10;
const MODE_FB_MODIFIERS: u32 = 2;
const OBJECT_CRTC: u32 = 0xcccc_cccc;
const OBJECT_CONNECTOR: u32 = 0xc0c0_c0c0;
const OBJECT_PLANE: u32 = 0xeeee_eeee;
const CONNECTED: c_int = 1;
const DISCONNECTED: c_int = 2;
const CRTC_SEQUENCE_RELATIVE: u32 = 1;
const CRTC_SEQUENCE_NEXT_ON_MISS: u32 = 2;

unsafe extern "C" {
    fn drmGetVersion(fd: c_int) -> *mut DrmVersion;
    fn drmFreeVersion(v: *mut DrmVersion);
    fn drmGetCap(fd: c_int, capability: u64, value: *mut u64) -> c_int;
    fn drmSetClientCap(fd: c_int, capability: u64, value: u64) -> c_int;
    fn drmSetMaster(fd: c_int) -> c_int;
    fn drmDropMaster(fd: c_int) -> c_int;
    fn drmModeGetResources(fd: c_int) -> *mut DrmModeRes;
    fn drmModeFreeResources(p: *mut DrmModeRes);
    fn drmModeGetConnector(fd: c_int, id: u32) -> *mut DrmModeConnector;
    fn drmModeFreeConnector(p: *mut DrmModeConnector);
    fn drmModeGetEncoder(fd: c_int, id: u32) -> *mut DrmModeEncoder;
    fn drmModeFreeEncoder(p: *mut DrmModeEncoder);
    fn drmModeGetCrtc(fd: c_int, id: u32) -> *mut DrmModeCrtc;
    fn drmModeFreeCrtc(p: *mut DrmModeCrtc);
    fn drmModeGetPlaneResources(fd: c_int) -> *mut DrmModePlaneRes;
    fn drmModeFreePlaneResources(p: *mut DrmModePlaneRes);
    fn drmModeGetPlane(fd: c_int, id: u32) -> *mut DrmModePlane;
    fn drmModeFreePlane(p: *mut DrmModePlane);
    fn drmModeObjectGetProperties(fd: c_int, id: u32, kind: u32) -> *mut DrmModeObjectProperties;
    fn drmModeFreeObjectProperties(p: *mut DrmModeObjectProperties);
    fn drmModeGetProperty(fd: c_int, id: u32) -> *mut DrmModePropertyRes;
    fn drmModeFreeProperty(p: *mut DrmModePropertyRes);
    fn drmModeGetPropertyBlob(fd: c_int, id: u32) -> *mut DrmModePropertyBlobRes;
    fn drmModeFreePropertyBlob(p: *mut DrmModePropertyBlobRes);
    fn drmModeCreatePropertyBlob(
        fd: c_int,
        data: *const c_void,
        size: usize,
        id: *mut u32,
    ) -> c_int;
    fn drmModeDestroyPropertyBlob(fd: c_int, id: u32) -> c_int;
    fn drmModeAtomicAlloc() -> *mut DrmModeAtomicReq;
    fn drmModeAtomicFree(req: *mut DrmModeAtomicReq);
    fn drmModeAtomicAddProperty(
        req: *mut DrmModeAtomicReq,
        object: u32,
        property: u32,
        value: u64,
    ) -> c_int;
    fn drmModeAtomicCommit(
        fd: c_int,
        req: *mut DrmModeAtomicReq,
        flags: u32,
        user_data: *mut c_void,
    ) -> c_int;
    fn drmPrimeFDToHandle(fd: c_int, prime_fd: c_int, handle: *mut u32) -> c_int;
    fn drmPrimeHandleToFD(fd: c_int, handle: u32, flags: u32, prime_fd: *mut c_int) -> c_int;
    fn drmCloseBufferHandle(fd: c_int, handle: u32) -> c_int;
    fn drmModeAddFB2WithModifiers(
        fd: c_int,
        width: u32,
        height: u32,
        format: u32,
        handles: *const u32,
        pitches: *const u32,
        offsets: *const u32,
        modifiers: *const u64,
        fb: *mut u32,
        flags: u32,
    ) -> c_int;
    fn drmModeRmFB(fd: c_int, fb: u32) -> c_int;
    fn drmModeCloseFB(fd: c_int, fb: u32) -> c_int;
    fn drmModeCreateDumbBuffer(
        fd: c_int,
        width: u32,
        height: u32,
        bpp: u32,
        flags: u32,
        handle: *mut u32,
        pitch: *mut u32,
        size: *mut u64,
    ) -> c_int;
    fn drmModeDestroyDumbBuffer(fd: c_int, handle: u32) -> c_int;
    fn drmModeMapDumbBuffer(fd: c_int, handle: u32, offset: *mut u64) -> c_int;
    fn drmCrtcQueueSequence(
        fd: c_int,
        crtc: u32,
        flags: u32,
        sequence: u64,
        queued: *mut u64,
        user_data: u64,
    ) -> c_int;
}

/// A libdrm return code as an `io::Result`: libdrm gives -1 with errno for most calls and a
/// negative errno for some (the dumb-buffer calls).
fn check(ret: c_int) -> io::Result<()> {
    if ret >= 0 {
        Ok(())
    } else if ret == -1 {
        Err(io::Error::last_os_error())
    } else {
        Err(io::Error::from_raw_os_error(-ret))
    }
}

/// Something libdrm allocated, freed on drop by its own free function.
struct Owned<T> {
    ptr: *mut T,
    free: unsafe extern "C" fn(*mut T),
}

impl<T> Owned<T> {
    /// `None` for a null pointer (libdrm's way of failing; errno says why).
    fn new(ptr: *mut T, free: unsafe extern "C" fn(*mut T)) -> Option<Owned<T>> {
        (!ptr.is_null()).then_some(Owned { ptr, free })
    }

    fn get(&self) -> &T {
        // SAFETY: `ptr` is non-null, came from the libdrm call that matches `free`, and stays
        // valid until drop; nothing else frees or writes it.
        unsafe { &*self.ptr }
    }
}

impl<T> Drop for Owned<T> {
    fn drop(&mut self) {
        // SAFETY: `ptr` came from the allocation `free` releases, and is freed once.
        unsafe { (self.free)(self.ptr) };
    }
}

/// A libdrm array as a slice; empty for null or a non-positive count.
///
/// # Safety
/// `ptr` must point to `count` valid elements that outlive `'a` (they belong to an `Owned`
/// the caller borrows for `'a`).
unsafe fn slice<'a, U>(ptr: *const U, count: i64) -> &'a [U] {
    if ptr.is_null() || count <= 0 {
        &[]
    } else {
        // SAFETY: the caller's contract.
        unsafe { std::slice::from_raw_parts(ptr, count as usize) }
    }
}

fn c_name(raw: &[c_char]) -> String {
    let bytes: Vec<u8> = raw
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c.to_ne_bytes()[0])
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn mode_from(m: &DrmModeModeInfo) -> ModeTiming {
    ModeTiming {
        clock_khz: m.clock,
        hdisplay: m.hdisplay,
        hsync_start: m.hsync_start,
        hsync_end: m.hsync_end,
        htotal: m.htotal,
        hskew: m.hskew,
        vdisplay: m.vdisplay,
        vsync_start: m.vsync_start,
        vsync_end: m.vsync_end,
        vtotal: m.vtotal,
        vscan: m.vscan,
        vrefresh: m.vrefresh,
        flags: m.flags,
        type_: m.type_,
        name: c_name(&m.name),
    }
}

/// The kernel's connector type names (drm_connector.c), for "HDMI-A-1".
fn connector_type_name(t: u32) -> &'static str {
    const NAMES: [&str; 21] = [
        "Unknown",
        "VGA",
        "DVI-I",
        "DVI-D",
        "DVI-A",
        "Composite",
        "SVIDEO",
        "LVDS",
        "Component",
        "DIN",
        "DP",
        "HDMI-A",
        "HDMI-B",
        "TV",
        "eDP",
        "Virtual",
        "DSI",
        "DPI",
        "Writeback",
        "SPI",
        "USB",
    ];
    NAMES.get(t as usize).copied().unwrap_or("Unknown")
}

/// The DRM device: a card node opened read-write, non-blocking (for the event reads). The fd is
/// shared with the dumb buffers, so it stays open until the last of them is gone.
pub struct DrmDevice {
    file: Arc<File>,
    path: PathBuf,
    driver: String,
}

impl DrmDevice {
    fn fd(&self) -> c_int {
        self.file.as_raw_fd()
    }

    fn open_path(path: &Path) -> io::Result<DrmDevice> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(path)?;
        let mut d = DrmDevice {
            file: Arc::new(file),
            path: path.to_path_buf(),
            driver: String::new(),
        };
        d.driver = d.driver_name().unwrap_or_default();
        Ok(d)
    }

    fn driver_name(&self) -> Option<String> {
        // SAFETY: the fd is open; drmGetVersion returns null or a struct freed by
        // drmFreeVersion.
        let v = Owned::new(unsafe { drmGetVersion(self.fd()) }, drmFreeVersion)?;
        let v = v.get();
        if v.name.is_null() || v.name_len <= 0 {
            return None;
        }
        // SAFETY: libdrm allocated `name_len` bytes (plus a NUL) at `name`, alive with `v`.
        let bytes = unsafe { slice(v.name.cast::<u8>(), i64::from(v.name_len)) };
        Some(String::from_utf8_lossy(bytes).into_owned())
    }

    fn set_client_caps(&self) -> io::Result<()> {
        // SAFETY: plain ioctls on an open fd.
        check(unsafe { drmSetClientCap(self.fd(), CLIENT_CAP_UNIVERSAL_PLANES, 1) })?;
        // SAFETY: as above.
        check(unsafe { drmSetClientCap(self.fd(), CLIENT_CAP_ATOMIC, 1) })
    }

    fn cap(&self, cap: u64) -> Option<u64> {
        let mut v = 0u64;
        // SAFETY: `v` is a valid u64 for the result.
        let r = unsafe { drmGetCap(self.fd(), cap, &mut v) };
        (r == 0).then_some(v)
    }

    fn set_master(&self, master: bool) -> io::Result<()> {
        // SAFETY: plain ioctls on an open fd.
        check(unsafe {
            if master {
                drmSetMaster(self.fd())
            } else {
                drmDropMaster(self.fd())
            }
        })
    }

    fn blob(&self, id: u32) -> Option<Vec<u8>> {
        if id == 0 {
            return None;
        }
        // SAFETY: returns null or a blob freed by drmModeFreePropertyBlob.
        let b = Owned::new(
            unsafe { drmModeGetPropertyBlob(self.fd(), id) },
            drmModeFreePropertyBlob,
        )?;
        let b = b.get();
        // SAFETY: `data` holds `length` bytes for as long as `b` lives.
        let bytes = unsafe { slice(b.data.cast::<u8>(), i64::from(b.length)) };
        Some(bytes.to_vec())
    }

    fn property(&self, id: u32, value: u64) -> Option<Prop> {
        // SAFETY: returns null or a property freed by drmModeFreeProperty.
        let p = Owned::new(
            unsafe { drmModeGetProperty(self.fd(), id) },
            drmModeFreeProperty,
        )?;
        let p = p.get();
        // SAFETY: the arrays hold their counts of elements while `p` lives.
        let values = unsafe { slice(p.values, i64::from(p.count_values)) };
        // SAFETY: as above.
        let enums = unsafe { slice(p.enums, i64::from(p.count_enums)) };
        let names = || {
            enums
                .iter()
                .map(|e| (c_name(&e.name), e.value))
                .collect::<Vec<_>>()
        };
        let ext = p.flags & PROP_EXTENDED_TYPE;
        let kind = if ext == PROP_OBJECT {
            PropKind::Object
        } else if ext == PROP_SIGNED_RANGE {
            PropKind::SignedRange {
                min: values.first().map_or(0, |&v| v as i64),
                max: values.get(1).map_or(0, |&v| v as i64),
            }
        } else if p.flags & PROP_RANGE != 0 {
            PropKind::Range {
                min: values.first().copied().unwrap_or(0),
                max: values.get(1).copied().unwrap_or(0),
            }
        } else if p.flags & PROP_ENUM != 0 {
            PropKind::Enum(names())
        } else if p.flags & PROP_BITMASK != 0 {
            PropKind::Bitmask(names())
        } else if p.flags & PROP_BLOB != 0 {
            PropKind::Blob
        } else {
            PropKind::Unknown
        };
        Some(Prop {
            id: p.prop_id,
            name: c_name(&p.name),
            kind,
            immutable: p.flags & PROP_IMMUTABLE != 0,
            value,
        })
    }

    fn object_props(&self, id: u32, kind: u32) -> Props {
        // SAFETY: returns null or a list freed by drmModeFreeObjectProperties.
        let Some(list) = Owned::new(
            unsafe { drmModeObjectGetProperties(self.fd(), id, kind) },
            drmModeFreeObjectProperties,
        ) else {
            return Props::default();
        };
        let l = list.get();
        // SAFETY: both arrays hold `count_props` elements while `list` lives.
        let ids = unsafe { slice(l.props, i64::from(l.count_props)) };
        // SAFETY: as above.
        let values = unsafe { slice(l.prop_values, i64::from(l.count_props)) };
        Props(
            ids.iter()
                .zip(values)
                .filter_map(|(&pid, &v)| self.property(pid, v))
                .collect(),
        )
    }

    fn encoder(&self, id: u32) -> Option<(u32, u32)> {
        // SAFETY: returns null or an encoder freed by drmModeFreeEncoder.
        let e = Owned::new(
            unsafe { drmModeGetEncoder(self.fd(), id) },
            drmModeFreeEncoder,
        )?;
        Some((e.get().crtc_id, e.get().possible_crtcs))
    }

    fn connector(&self, id: u32) -> Option<ConnectorInfo> {
        self.read_connector(id).ok()
    }

    /// Reads connector `id`. This probes it (the kernel reads the EDID and lists the modes
    /// again) when the fd is DRM master; otherwise the kernel answers what it last probed.
    fn read_connector(&self, id: u32) -> io::Result<ConnectorInfo> {
        // SAFETY: returns null (errno set) or a connector freed by drmModeFreeConnector.
        let c = Owned::new(
            unsafe { drmModeGetConnector(self.fd(), id) },
            drmModeFreeConnector,
        )
        .ok_or_else(io::Error::last_os_error)?;
        let c = c.get();
        // SAFETY: the arrays hold their counts of elements while `c` lives.
        let modes = unsafe { slice(c.modes, i64::from(c.count_modes)) };
        // SAFETY: as above.
        let encoders = unsafe { slice(c.encoders, i64::from(c.count_encoders)) };
        let props = self.object_props(id, OBJECT_CONNECTOR);
        let edid = props.get("EDID").and_then(|p| self.blob(p.value as u32));
        let mut possible = 0;
        for &e in encoders {
            if let Some((_, p)) = self.encoder(e) {
                possible |= p;
            }
        }
        let current_crtc = (c.encoder_id != 0)
            .then(|| self.encoder(c.encoder_id))
            .flatten()
            .map(|(crtc, _)| crtc)
            .filter(|&c| c != 0);
        Ok(ConnectorInfo {
            id: c.connector_id,
            name: format!(
                "{}-{}",
                connector_type_name(c.connector_type),
                c.connector_type_id
            ),
            connection: match c.connection {
                CONNECTED => Connection::Connected,
                DISCONNECTED => Connection::Disconnected,
                _ => Connection::Unknown,
            },
            modes: modes.iter().map(mode_from).collect(),
            props,
            edid,
            possible_crtcs: possible,
            current_crtc,
        })
    }

    fn connector_names(&self) -> Vec<String> {
        // SAFETY: returns null or resources freed by drmModeFreeResources.
        let Some(res) = Owned::new(
            unsafe { drmModeGetResources(self.fd()) },
            drmModeFreeResources,
        ) else {
            return Vec::new();
        };
        let r = res.get();
        // SAFETY: `connectors` holds `count_connectors` ids while `res` lives.
        let ids = unsafe { slice(r.connectors, i64::from(r.count_connectors)) };
        ids.iter()
            .filter_map(|&id| self.connector(id))
            .map(|c| c.name)
            .collect()
    }
}

/// The display's connector probe: a forced probe through the master's descriptor, and the
/// DDC bus asked directly.
struct DrmProbe {
    dev: DrmDevice,
    /// Looked up on first use: `None` inside when sysfs names no bus.
    ddc: Option<Option<Ddc>>,
    /// The bus couldn't be asked (said once).
    ddc_failed: bool,
}

impl ConnectorProbe for DrmProbe {
    fn probe_connector(&mut self, id: u32) -> io::Result<ConnectorInfo> {
        self.dev.read_connector(id)
    }

    fn edid_answers(&mut self, name: &str) -> Option<bool> {
        if self.ddc_failed {
            return None;
        }
        if self.ddc.is_none() {
            let card = self
                .dev
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let found = Ddc::for_connector(&card, name);
            if found.is_none() {
                log!(
                    "no DDC bus for {card}-{name} in sysfs: looking for the TV with the kernel's probe (a kernel log line each)"
                );
            }
            self.ddc = Some(found);
        }
        let ddc = self.ddc.as_mut()?.as_mut()?;
        match ddc.edid_answers() {
            Ok(answers) => Some(answers),
            Err(e) => {
                log!(
                    "can't ask the DDC bus {} ({e}): looking for the TV with the kernel's probe (a kernel log line each)",
                    ddc.node().display()
                );
                self.ddc_failed = true;
                None
            }
        }
    }
}

impl Device for DrmDevice {
    fn name(&self) -> String {
        format!("{} ({})", self.path.display(), self.driver)
    }

    fn connector_probe(&self) -> Box<dyn ConnectorProbe> {
        // the same open file: GETCONNECTOR from it is the master's (a forced probe); libdrm's
        // calls are plain ioctls, safe beside the commits made on the other thread
        Box::new(DrmProbe {
            dev: DrmDevice {
                file: self.file.clone(),
                path: self.path.clone(),
                driver: self.driver.clone(),
            },
            ddc: None,
            ddc_failed: false,
        })
    }

    fn topology(&mut self) -> io::Result<Topology> {
        // SAFETY: returns null or resources freed by drmModeFreeResources.
        let res = Owned::new(
            unsafe { drmModeGetResources(self.fd()) },
            drmModeFreeResources,
        )
        .ok_or_else(io::Error::last_os_error)?;
        let r = res.get();
        // SAFETY: the arrays hold their counts while `res` lives.
        let crtc_ids = unsafe { slice(r.crtcs, i64::from(r.count_crtcs)) };
        // SAFETY: as above.
        let conn_ids = unsafe { slice(r.connectors, i64::from(r.count_connectors)) };
        let connectors = conn_ids
            .iter()
            .filter_map(|&id| self.connector(id))
            .collect();
        let mut crtcs = Vec::new();
        for (index, &id) in crtc_ids.iter().enumerate() {
            // SAFETY: returns null or a CRTC freed by drmModeFreeCrtc.
            let Some(c) = Owned::new(unsafe { drmModeGetCrtc(self.fd(), id) }, drmModeFreeCrtc)
            else {
                continue;
            };
            let c = c.get();
            crtcs.push(CrtcInfo {
                id,
                index: index as u32,
                mode: (c.mode_valid != 0).then(|| mode_from(&c.mode)),
                props: self.object_props(id, OBJECT_CRTC),
            });
        }
        let mut planes = Vec::new();
        // SAFETY: returns null or plane resources freed by drmModeFreePlaneResources.
        if let Some(pres) = Owned::new(
            unsafe { drmModeGetPlaneResources(self.fd()) },
            drmModeFreePlaneResources,
        ) {
            let pr = pres.get();
            // SAFETY: `planes` holds `count_planes` ids while `pres` lives.
            let ids = unsafe { slice(pr.planes, i64::from(pr.count_planes)) };
            for &id in ids {
                // SAFETY: returns null or a plane freed by drmModeFreePlane.
                let Some(p) =
                    Owned::new(unsafe { drmModeGetPlane(self.fd(), id) }, drmModeFreePlane)
                else {
                    continue;
                };
                let p = p.get();
                let props = self.object_props(id, OBJECT_PLANE);
                let kind = match props.get("type").and_then(|t| t.enum_name(t.value)) {
                    Some("Primary") => PlaneType::Primary,
                    Some("Cursor") => PlaneType::Cursor,
                    _ => PlaneType::Overlay,
                };
                let in_formats = props
                    .get("IN_FORMATS")
                    .and_then(|b| self.blob(b.value as u32))
                    .and_then(|b| formats::parse_in_formats(&b));
                let formats = match in_formats {
                    Some(f) => f,
                    None => {
                        // SAFETY: `formats` holds `count_formats` fourccs while `p` lives.
                        let list = unsafe { slice(p.formats, i64::from(p.count_formats)) };
                        list.iter()
                            .map(|&f| FormatModifiers {
                                format: f,
                                modifiers: vec![formats::MOD_LINEAR],
                            })
                            .collect()
                    }
                };
                planes.push(PlaneInfo {
                    id,
                    kind,
                    possible_crtcs: p.possible_crtcs,
                    formats,
                    props,
                    crtc_id: p.crtc_id,
                });
            }
        }
        Ok(Topology {
            driver: self.driver.clone(),
            connectors,
            crtcs,
            planes,
            monotonic_timestamps: self.cap(CAP_TIMESTAMP_MONOTONIC) == Some(1),
            fb_modifiers: self.cap(CAP_ADDFB2_MODIFIERS) == Some(1),
        })
    }

    fn commit(&mut self, props: &[(u32, u32, u64)], flags: u32, tag: u64) -> io::Result<()> {
        // SAFETY: returns null or a request freed by drmModeAtomicFree.
        let req = Owned::new(unsafe { drmModeAtomicAlloc() }, drmModeAtomicFree)
            .ok_or_else(io::Error::last_os_error)?;
        for &(obj, prop, value) in props {
            // SAFETY: `req` is a live request; the call copies the triple.
            let r = unsafe { drmModeAtomicAddProperty(req.ptr, obj, prop, value) };
            if r < 0 {
                return Err(io::Error::from_raw_os_error(-r));
            }
        }
        // the kernel hands `user_data` back in the event as a number; nothing dereferences it
        let user_data = std::ptr::without_provenance_mut::<c_void>(tag as usize);
        // SAFETY: `req` is live for the call; `user_data` is only copied into the event.
        check(unsafe { drmModeAtomicCommit(self.fd(), req.ptr, flags, user_data) })
    }

    fn create_blob(&mut self, data: &[u8]) -> io::Result<u32> {
        let mut id = 0u32;
        // SAFETY: `data` is valid for its length; the kernel copies it.
        check(unsafe {
            drmModeCreatePropertyBlob(self.fd(), data.as_ptr().cast(), data.len(), &mut id)
        })?;
        Ok(id)
    }

    fn destroy_blob(&mut self, id: u32) -> io::Result<()> {
        // SAFETY: a plain ioctl.
        check(unsafe { drmModeDestroyPropertyBlob(self.fd(), id) })
    }

    fn add_prime_fb(&mut self, desc: &PrimeDesc) -> io::Result<u32> {
        if desc.objects.is_empty()
            || desc.objects.len() > 4
            || desc.planes.is_empty()
            || desc.planes.len() > 4
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "frame with no or too many objects or planes",
            ));
        }
        let mut obj_handles = Vec::with_capacity(desc.objects.len());
        for o in &desc.objects {
            let mut h = 0u32;
            // SAFETY: `o.fd` is the frame's dma-buf, open while the frame lives (the caller
            // holds it); the call only reads it.
            let r = check(unsafe { drmPrimeFDToHandle(self.fd(), o.fd, &mut h) });
            if let Err(e) = r {
                self.close_handles(&obj_handles);
                return Err(e);
            }
            obj_handles.push(h);
        }
        let mut handles = [0u32; 4];
        let mut pitches = [0u32; 4];
        let mut offsets = [0u32; 4];
        let mut modifiers = [0u64; 4];
        for (i, p) in desc.planes.iter().enumerate() {
            let Some(&h) = obj_handles.get(p.object) else {
                self.close_handles(&obj_handles);
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "plane refers to a missing object",
                ));
            };
            handles[i] = h;
            pitches[i] = p.pitch;
            offsets[i] = p.offset;
            modifiers[i] = desc.objects[p.object].modifier;
        }
        let mut fb = 0u32;
        // SAFETY: the four arrays have the four elements the call reads; `fb` takes the id.
        let r = check(unsafe {
            drmModeAddFB2WithModifiers(
                self.fd(),
                desc.width + desc.crop_left,
                desc.height + desc.crop_top,
                desc.format,
                handles.as_ptr(),
                pitches.as_ptr(),
                offsets.as_ptr(),
                modifiers.as_ptr(),
                &mut fb,
                MODE_FB_MODIFIERS,
            )
        });
        // the framebuffer holds its own reference to the buffers
        self.close_handles(&obj_handles);
        r.map(|()| fb)
    }

    fn remove_fb(&mut self, fb: u32) -> io::Result<()> {
        // SAFETY: plain ioctls; CLOSEFB (6.8+) keeps a scanned-out buffer alive, RMFB is the
        // fallback on older kernels.
        match check(unsafe { drmModeCloseFB(self.fd(), fb) }) {
            Ok(()) => Ok(()),
            // SAFETY: as above.
            Err(_) => check(unsafe { drmModeRmFB(self.fd(), fb) }),
        }
    }

    fn buffer_key(&mut self, fd: RawFd) -> io::Result<u64> {
        sys::inode(fd)
    }

    fn create_dumb(&mut self, width: u32, height: u32) -> io::Result<Box<dyn DumbBuffer>> {
        self.dumb(width, height)
    }

    fn dumb_maker(&self) -> Box<dyn DumbMaker> {
        // the same open file: dumb buffers made on it from the demux thread are plain
        // ioctls, safe beside the commits the presenter makes
        Box::new(DrmDumbMaker {
            dev: DrmDevice {
                file: self.file.clone(),
                path: self.path.clone(),
                driver: self.driver.clone(),
            },
        })
    }

    fn queue_vblank(&mut self, crtc: u32, tag: u64) -> io::Result<()> {
        let mut queued = 0u64;
        // SAFETY: `queued` takes the sequence; `tag` is copied into the event.
        check(unsafe {
            drmCrtcQueueSequence(
                self.fd(),
                crtc,
                CRTC_SEQUENCE_RELATIVE | CRTC_SEQUENCE_NEXT_ON_MISS,
                1,
                &mut queued,
                tag,
            )
        })
    }

    fn read_events(&mut self) -> io::Result<Vec<DrmEvent>> {
        let mut buf = [0u8; 1024];
        match (&*self.file).read(&mut buf) {
            Ok(n) => Ok(parse_events(&buf[..n])),
            Err(e)
                if e.kind() == io::ErrorKind::WouldBlock
                    || e.kind() == io::ErrorKind::Interrupted =>
            {
                Ok(Vec::new())
            }
            Err(e) => Err(e),
        }
    }

    fn raw_fd(&self) -> Option<RawFd> {
        Some(self.fd())
    }

    fn now_us(&self) -> i64 {
        sys::monotonic_us()
    }
}

impl DrmDevice {
    /// A dumb ARGB8888 buffer, mapped, with its framebuffer.
    fn dumb(&self, width: u32, height: u32) -> io::Result<Box<dyn DumbBuffer>> {
        let (mut handle, mut pitch, mut size) = (0u32, 0u32, 0u64);
        // SAFETY: the out-parameters are valid; flags must be 0.
        check(unsafe {
            drmModeCreateDumbBuffer(
                self.fd(),
                width,
                height,
                32,
                0,
                &mut handle,
                &mut pitch,
                &mut size,
            )
        })?;
        let fd = self.fd();
        let destroy = |h: u32| {
            // SAFETY: a plain ioctl on a handle this call made.
            unsafe { drmModeDestroyDumbBuffer(fd, h) };
        };
        let mut offset = 0u64;
        // SAFETY: as above.
        if let Err(e) = check(unsafe { drmModeMapDumbBuffer(fd, handle, &mut offset) }) {
            destroy(handle);
            return Err(e);
        }
        let map = match sys::Mapping::new(fd, size as usize, offset) {
            Ok(m) => m,
            Err(e) => {
                destroy(handle);
                return Err(e);
            }
        };
        let handles = [handle, 0, 0, 0];
        let pitches = [pitch, 0, 0, 0];
        let offsets = [0u32; 4];
        let modifiers = [0u64; 4];
        let mut fb = 0u32;
        // SAFETY: the arrays have four elements; no modifiers flag, so linear.
        let r = check(unsafe {
            drmModeAddFB2WithModifiers(
                fd,
                width,
                height,
                formats::ARGB8888,
                handles.as_ptr(),
                pitches.as_ptr(),
                offsets.as_ptr(),
                modifiers.as_ptr(),
                &mut fb,
                0,
            )
        });
        if let Err(e) = r {
            drop(map);
            destroy(handle);
            return Err(e);
        }
        Ok(Box::new(DrmDumb {
            map,
            file: self.file.clone(),
            handle,
            fb,
            width,
            height,
            pitch,
        }))
    }

    fn close_handles(&self, handles: &[u32]) {
        let mut done: Vec<u32> = Vec::new();
        for &h in handles {
            if !done.contains(&h) {
                // SAFETY: a plain ioctl; the same dma-buf gives the same handle, closed once.
                unsafe { drmCloseBufferHandle(self.fd(), h) };
                done.push(h);
            }
        }
    }
}

/// [`DumbMaker`] on the display's open file.
struct DrmDumbMaker {
    dev: DrmDevice,
}

impl DumbMaker for DrmDumbMaker {
    fn create_dumb(&self, width: u32, height: u32) -> io::Result<Box<dyn DumbBuffer>> {
        self.dev.dumb(width, height)
    }
}

/// A dumb buffer with its mapping and framebuffer; the DRM fd stays open while it lives.
struct DrmDumb {
    map: sys::Mapping,
    file: Arc<File>,
    handle: u32,
    fb: u32,
    width: u32,
    height: u32,
    pitch: u32,
}

impl DumbBuffer for DrmDumb {
    fn fb_id(&self) -> u32 {
        self.fb
    }
    fn width(&self) -> u32 {
        self.width
    }
    fn height(&self) -> u32 {
        self.height
    }
    fn stride(&self) -> u32 {
        self.pitch
    }
    fn pixels(&mut self) -> &mut [u8] {
        self.map.as_mut_slice()
    }
    fn export(&self) -> io::Result<OwnedFd> {
        let mut out: c_int = -1;
        // close-on-exec only (DRM_CLOEXEC): the GPU imports it as it is, and nothing maps it
        // for the CPU (a UI never reads these buffers back, ADR-0012)
        let flags = libc::O_CLOEXEC as u32;
        // SAFETY: `out` takes the new descriptor; `handle` is this buffer's own GEM handle,
        // live while `self` is, on the DRM fd `file` holds open.
        check(unsafe { drmPrimeHandleToFD(self.file.as_raw_fd(), self.handle, flags, &mut out) })?;
        if out < 0 {
            return Err(io::Error::other("PRIME_HANDLE_TO_FD gave no descriptor"));
        }
        // SAFETY: the kernel just installed `out` as a new descriptor of this process, which
        // nothing else owns.
        Ok(unsafe { OwnedFd::from_raw_fd(out) })
    }
}

impl Drop for DrmDumb {
    fn drop(&mut self) {
        let fd = self.file.as_raw_fd();
        // SAFETY: plain ioctls on the framebuffer and handle this buffer made; the fd is held
        // open by `file`. The mapping is unmapped when `map` drops.
        unsafe {
            if drmModeCloseFB(fd, self.fb) != 0 {
                drmModeRmFB(fd, self.fb);
            }
            drmModeDestroyDumbBuffer(fd, self.handle);
        }
    }
}

fn candidates(settings: &Settings) -> Vec<PathBuf> {
    match &settings.drm_device {
        Some(p) => vec![p.clone()],
        None => (0..16)
            .map(|i| PathBuf::from(format!("/dev/dri/card{i}")))
            .filter(|p| p.exists())
            .collect(),
    }
}

/// Opens the display's device: the configured path, or the first vc4 card with the connector.
pub fn open(settings: &Settings, master: bool) -> Result<Box<dyn Device>, DisplayError> {
    let explicit = settings.drm_device.is_some();
    let mut seen = Vec::new();
    for path in candidates(settings) {
        let dev = match DrmDevice::open_path(&path) {
            Ok(d) => d,
            Err(e) => {
                log!("{}: can't open: {e}", path.display());
                continue;
            }
        };
        if let Err(e) = dev.set_client_caps() {
            log!(
                "{} ({}): no atomic modesetting: {e}",
                path.display(),
                dev.driver
            );
            continue;
        }
        if !explicit && dev.driver != "vc4" {
            seen.push(format!("{} ({})", path.display(), dev.driver));
            continue;
        }
        let names = dev.connector_names();
        if !names.contains(&settings.connector) {
            seen.push(format!(
                "{} ({}: {})",
                path.display(),
                dev.driver,
                names.join(", ")
            ));
            continue;
        }
        match dev.set_master(master) {
            Ok(()) => log!(
                "{} ({}): {}",
                path.display(),
                dev.driver,
                if master {
                    "DRM master"
                } else {
                    "not master (read only)"
                }
            ),
            Err(e) if master => log!(
                "{} ({}): drmSetMaster failed: {e} (another program holds the display?)",
                path.display(),
                dev.driver
            ),
            Err(_) => {}
        }
        return Ok(Box::new(dev));
    }
    Err(DisplayError::Unsupported(format!(
        "no DRM card with driver vc4 and connector {} (seen: {})",
        settings.connector,
        if seen.is_empty() {
            "none".to_string()
        } else {
            seen.join("; ")
        }
    )))
}

/// Every card, read-only, for `--probe`.
pub fn probe_report(settings: &Settings) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    let paths: Vec<PathBuf> = (0..16)
        .map(|i| PathBuf::from(format!("/dev/dri/card{i}")))
        .filter(|p| p.exists())
        .collect();
    if paths.is_empty() {
        let _ = writeln!(s, "display: no /dev/dri/card*");
    }
    for path in paths {
        let mut dev = match DrmDevice::open_path(&path) {
            Ok(d) => d,
            Err(e) => {
                let _ = writeln!(s, "display: {}: can't open: {e}", path.display());
                continue;
            }
        };
        let _ = dev.set_master(false);
        let caps = dev.set_client_caps();
        let _ = writeln!(
            s,
            "display: {} driver {}{}{}",
            path.display(),
            dev.driver,
            if settings.drm_device.as_ref() == Some(&path) {
                " (TERN_DRM_DEVICE)"
            } else {
                ""
            },
            match caps {
                Ok(()) => String::new(),
                Err(e) => format!(", no atomic: {e}"),
            }
        );
        match dev.topology() {
            Ok(t) => s.push_str(&crate::describe_topology(&t)),
            Err(e) => {
                let _ = writeln!(s, "  can't read the topology: {e}");
            }
        }
    }
    s
}
