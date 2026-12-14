// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Binding module: the DRM ioctls of the display path, on a card the program opened itself.
//! Structures and request numbers from Linux 6.18's `include/uapi/drm/drm.h` (the core
//! ioctls, `struct drm_event_vblank`) and `include/uapi/drm/drm_mode.h` (KMS), laid out
//! `repr(C)` field by field; the tests hold their sizes to the request numbers libdrm uses.

use std::ffi::c_char;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::ptr;

// _IOC(dir, 'd', nr, size) of the generic ioctl layout (include/uapi/asm-generic/ioctl.h):
// nr in bits 0-7, the type in 8-15, the size in 16-29, the direction in 30-31.
const fn ioc(dir: u64, nr: u64, size: usize) -> u64 {
    (dir << 30) | ((size as u64) << 16) | ((b'd' as u64) << 8) | nr
}
const fn iowr(nr: u64, size: usize) -> u64 {
    ioc(3, nr, size)
}
const fn iow(nr: u64, size: usize) -> u64 {
    ioc(1, nr, size)
}

pub const CLIENT_CAP_UNIVERSAL_PLANES: u64 = 2;
pub const CLIENT_CAP_ATOMIC: u64 = 3;
pub const OBJECT_CRTC: u32 = 0xcccc_cccc;
pub const OBJECT_CONNECTOR: u32 = 0xc0c0_c0c0;
pub const OBJECT_PLANE: u32 = 0xeeee_eeee;
pub const PAGE_FLIP_EVENT: u32 = 0x01;
pub const ATOMIC_TEST_ONLY: u32 = 0x0100;
pub const ATOMIC_NONBLOCK: u32 = 0x0200;
pub const ATOMIC_ALLOW_MODESET: u32 = 0x0400;
pub const EVENT_FLIP_COMPLETE: u32 = 0x02;
pub const MODE_TYPE_PREFERRED: u32 = 1 << 3;
pub const MODE_FLAG_INTERLACE: u32 = 1 << 4;
/// `connector_status_connected` (include/drm/drm_connector.h), as GETCONNECTOR reports it.
pub const CONNECTED: u32 = 1;
pub const CONNECTOR_HDMIA: u32 = 11;
pub const CONNECTOR_HDMIB: u32 = 12;
/// The plane `type` property's values (include/drm/drm_plane.h, `enum drm_plane_type`).
pub const PLANE_TYPE_OVERLAY: u64 = 0;
pub const PLANE_TYPE_PRIMARY: u64 = 1;
const DRM_CLOEXEC: u32 = libc::O_CLOEXEC as u32;

#[repr(C)]
struct Version {
    version_major: i32,
    version_minor: i32,
    version_patchlevel: i32,
    name_len: usize,
    name: *mut c_char,
    date_len: usize,
    date: *mut c_char,
    desc_len: usize,
    desc: *mut c_char,
}

#[repr(C)]
struct SetClientCap {
    capability: u64,
    value: u64,
}

#[repr(C)]
struct GemClose {
    handle: u32,
    pad: u32,
}

#[repr(C)]
struct PrimeHandle {
    handle: u32,
    flags: u32,
    fd: i32,
}

#[repr(C)]
#[derive(Default)]
struct CardRes {
    fb_id_ptr: u64,
    crtc_id_ptr: u64,
    connector_id_ptr: u64,
    encoder_id_ptr: u64,
    count_fbs: u32,
    count_crtcs: u32,
    count_connectors: u32,
    count_encoders: u32,
    min_width: u32,
    max_width: u32,
    min_height: u32,
    max_height: u32,
}

/// `struct drm_mode_modeinfo`: a display mode, as the kernel reports and takes it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModeInfo {
    pub clock: u32,
    pub hdisplay: u16,
    pub hsync_start: u16,
    pub hsync_end: u16,
    pub htotal: u16,
    pub hskew: u16,
    pub vdisplay: u16,
    pub vsync_start: u16,
    pub vsync_end: u16,
    pub vtotal: u16,
    pub vscan: u16,
    pub vrefresh: u32,
    pub flags: u32,
    pub type_: u32,
    pub name: [u8; 32],
}

#[repr(C)]
#[derive(Default)]
struct ModeCrtc {
    set_connectors_ptr: u64,
    count_connectors: u32,
    crtc_id: u32,
    fb_id: u32,
    x: u32,
    y: u32,
    gamma_size: u32,
    mode_valid: u32,
    mode: ModeInfo,
}

#[repr(C)]
#[derive(Default)]
struct GetEncoder {
    encoder_id: u32,
    encoder_type: u32,
    crtc_id: u32,
    possible_crtcs: u32,
    possible_clones: u32,
}

#[repr(C)]
#[derive(Default)]
struct GetConnector {
    encoders_ptr: u64,
    modes_ptr: u64,
    props_ptr: u64,
    prop_values_ptr: u64,
    count_modes: u32,
    count_props: u32,
    count_encoders: u32,
    encoder_id: u32,
    connector_id: u32,
    connector_type: u32,
    connector_type_id: u32,
    connection: u32,
    mm_width: u32,
    mm_height: u32,
    subpixel: u32,
    pad: u32,
}

#[repr(C)]
#[derive(Default)]
struct GetProperty {
    values_ptr: u64,
    enum_blob_ptr: u64,
    prop_id: u32,
    flags: u32,
    name: [u8; 32],
    count_values: u32,
    count_enum_blobs: u32,
}

#[repr(C)]
#[derive(Default)]
struct CreateDumb {
    height: u32,
    width: u32,
    bpp: u32,
    flags: u32,
    handle: u32,
    pitch: u32,
    size: u64,
}

#[repr(C)]
struct DestroyDumb {
    handle: u32,
}

#[repr(C)]
#[derive(Default)]
struct GetPlaneRes {
    plane_id_ptr: u64,
    count_planes: u32,
}

#[repr(C)]
#[derive(Default)]
struct GetPlane {
    plane_id: u32,
    crtc_id: u32,
    fb_id: u32,
    possible_crtcs: u32,
    gamma_size: u32,
    count_format_types: u32,
    format_type_ptr: u64,
}

#[repr(C)]
#[derive(Default)]
struct FbCmd2 {
    fb_id: u32,
    width: u32,
    height: u32,
    pixel_format: u32,
    flags: u32,
    handles: [u32; 4],
    pitches: [u32; 4],
    offsets: [u32; 4],
    modifier: [u64; 4],
}

#[repr(C)]
#[derive(Default)]
struct ObjGetProperties {
    props_ptr: u64,
    prop_values_ptr: u64,
    count_props: u32,
    obj_id: u32,
    obj_type: u32,
}

#[repr(C)]
#[derive(Default)]
struct Atomic {
    flags: u32,
    count_objs: u32,
    objs_ptr: u64,
    count_props_ptr: u64,
    props_ptr: u64,
    prop_values_ptr: u64,
    reserved: u64,
    user_data: u64,
}

#[repr(C)]
#[derive(Default)]
struct CreateBlob {
    data: u64,
    length: u32,
    blob_id: u32,
}

#[repr(C)]
struct DestroyBlob {
    blob_id: u32,
}

const IOCTL_VERSION: u64 = iowr(0x00, size_of::<Version>());
const IOCTL_GEM_CLOSE: u64 = iow(0x09, size_of::<GemClose>());
const IOCTL_SET_CLIENT_CAP: u64 = iow(0x0d, size_of::<SetClientCap>());
const IOCTL_PRIME_HANDLE_TO_FD: u64 = iowr(0x2d, size_of::<PrimeHandle>());
const IOCTL_PRIME_FD_TO_HANDLE: u64 = iowr(0x2e, size_of::<PrimeHandle>());
const IOCTL_MODE_GETRESOURCES: u64 = iowr(0xa0, size_of::<CardRes>());
const IOCTL_MODE_GETCRTC: u64 = iowr(0xa1, size_of::<ModeCrtc>());
const IOCTL_MODE_GETENCODER: u64 = iowr(0xa6, size_of::<GetEncoder>());
const IOCTL_MODE_GETCONNECTOR: u64 = iowr(0xa7, size_of::<GetConnector>());
const IOCTL_MODE_GETPROPERTY: u64 = iowr(0xaa, size_of::<GetProperty>());
const IOCTL_MODE_RMFB: u64 = iowr(0xaf, size_of::<u32>());
const IOCTL_MODE_CREATE_DUMB: u64 = iowr(0xb2, size_of::<CreateDumb>());
const IOCTL_MODE_DESTROY_DUMB: u64 = iowr(0xb4, size_of::<DestroyDumb>());
const IOCTL_MODE_GETPLANERESOURCES: u64 = iowr(0xb5, size_of::<GetPlaneRes>());
const IOCTL_MODE_GETPLANE: u64 = iowr(0xb6, size_of::<GetPlane>());
const IOCTL_MODE_ADDFB2: u64 = iowr(0xb8, size_of::<FbCmd2>());
const IOCTL_MODE_OBJ_GETPROPERTIES: u64 = iowr(0xb9, size_of::<ObjGetProperties>());
const IOCTL_MODE_ATOMIC: u64 = iowr(0xbc, size_of::<Atomic>());
const IOCTL_MODE_CREATEPROPBLOB: u64 = iowr(0xbd, size_of::<CreateBlob>());
const IOCTL_MODE_DESTROYPROPBLOB: u64 = iowr(0xbe, size_of::<DestroyBlob>());

/// What GETRESOURCES lists.
pub struct Resources {
    pub crtcs: Vec<u32>,
    pub connectors: Vec<u32>,
}

/// A connector as GETCONNECTOR reports it, without forcing a probe.
pub struct Connector {
    pub id: u32,
    pub kind: u32,
    pub kind_id: u32,
    pub connected: bool,
    pub encoder_id: u32,
    pub encoders: Vec<u32>,
    pub modes: Vec<ModeInfo>,
}

/// A plane as GETPLANE reports it.
pub struct Plane {
    pub crtc_id: u32,
    pub possible_crtcs: u32,
    pub formats: Vec<u32>,
}

/// A dumb buffer: its handle on the card, its pitch and size.
pub struct Dumb {
    pub handle: u32,
    pub pitch: u32,
    pub size: u64,
}

/// An atomic request as the kernel takes it: objects, each with its count of properties,
/// then the properties and their values in the same order.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct AtomicArrays {
    pub objs: Vec<u32>,
    pub counts: Vec<u32>,
    pub props: Vec<u32>,
    pub values: Vec<u64>,
}

/// A DRM device node, opened read-write by the program (`/dev/dri/cardN` or `renderDN`).
pub struct Card {
    file: File,
}

impl Card {
    /// Read-write, as KMS needs (libdrm opens the same way); std adds O_CLOEXEC. A device
    /// node only: the program writes no file (core/tern-core/tests/no_writes.rs).
    pub fn open(path: &str) -> io::Result<Card> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)?;
        Ok(Card { file })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }

    /// Runs one ioctl, again on EINTR or EAGAIN (as libdrm's drmIoctl), at most 64 times.
    ///
    /// # Safety
    ///
    /// `request` must be the number built for `T` (its size is in the number), and every
    /// user pointer inside `arg` must point at memory valid for what the kernel reads or
    /// writes there for that request, for the length the matching count gives.
    unsafe fn ioctl<T>(&self, request: u64, arg: &mut T) -> io::Result<()> {
        let mut tries = 0;
        loop {
            // SAFETY: `arg` is an exclusive reference to the structure the request was
            // built for, and its pointers are valid (this function's contract); the fd is
            // open for as long as `self`.
            let r = unsafe {
                libc::ioctl(
                    self.file.as_raw_fd(),
                    request as libc::Ioctl,
                    ptr::from_mut(arg),
                )
            };
            if r == 0 {
                return Ok(());
            }
            let e = io::Error::last_os_error();
            let again = matches!(e.raw_os_error(), Some(libc::EINTR) | Some(libc::EAGAIN));
            tries += 1;
            if !again || tries >= 64 {
                return Err(e);
            }
        }
    }

    /// The driver's name (`vc4`, `v3d`).
    pub fn driver(&self) -> io::Result<String> {
        let mut name = [0u8; 64];
        let mut v = Version {
            version_major: 0,
            version_minor: 0,
            version_patchlevel: 0,
            name_len: name.len(),
            name: name.as_mut_ptr().cast(),
            date_len: 0,
            date: ptr::null_mut(),
            desc_len: 0,
            desc: ptr::null_mut(),
        };
        // SAFETY: the request is VERSION's; `name` is valid for name_len bytes and outlives
        // the call; date and desc have length 0, so the kernel writes nothing there.
        unsafe { self.ioctl(IOCTL_VERSION, &mut v) }?;
        let len = v.name_len.min(name.len());
        Ok(c_string(&name[..len]))
    }

    pub fn set_client_cap(&self, capability: u64, value: u64) -> io::Result<()> {
        let mut c = SetClientCap { capability, value };
        // SAFETY: the request is SET_CLIENT_CAP's; the structure has no pointers.
        unsafe { self.ioctl(IOCTL_SET_CLIENT_CAP, &mut c) }
    }

    pub fn resources(&self) -> io::Result<Resources> {
        for _ in 0..4 {
            let mut r = CardRes::default();
            // SAFETY: the request is GETRESOURCES'; every count is 0, so the kernel writes
            // only the counts.
            unsafe { self.ioctl(IOCTL_MODE_GETRESOURCES, &mut r) }?;
            let mut crtcs = vec![0u32; r.count_crtcs as usize];
            let mut connectors = vec![0u32; r.count_connectors as usize];
            let (nc, nn) = (r.count_crtcs, r.count_connectors);
            let mut r2 = CardRes {
                crtc_id_ptr: crtcs.as_mut_ptr() as u64,
                connector_id_ptr: connectors.as_mut_ptr() as u64,
                count_crtcs: nc,
                count_connectors: nn,
                ..CardRes::default()
            };
            // SAFETY: the request is GETRESOURCES'; the crtc and connector arrays hold
            // count_crtcs and count_connectors u32s and outlive the call; the other counts
            // are 0.
            unsafe { self.ioctl(IOCTL_MODE_GETRESOURCES, &mut r2) }?;
            if r2.count_crtcs == nc && r2.count_connectors == nn {
                return Ok(Resources { crtcs, connectors });
            }
        }
        Err(io::Error::other("the card's resources kept changing"))
    }

    pub fn connector(&self, id: u32) -> io::Result<Connector> {
        for _ in 0..4 {
            // One mode's room in the first call: with count_modes 0 the kernel would probe
            // the connector (re-read the EDID) as master; libdrm's GetConnectorCurrent does
            // the same.
            let mut one = ModeInfo::default();
            let mut c = GetConnector {
                connector_id: id,
                modes_ptr: ptr::from_mut(&mut one) as u64,
                count_modes: 1,
                ..GetConnector::default()
            };
            // SAFETY: the request is GETCONNECTOR's; modes_ptr has room for count_modes (1)
            // mode and outlives the call; the other counts are 0.
            unsafe { self.ioctl(IOCTL_MODE_GETCONNECTOR, &mut c) }?;
            let (nm, ne) = (c.count_modes.max(1), c.count_encoders);
            let mut modes = vec![ModeInfo::default(); nm as usize];
            let mut encoders = vec![0u32; ne as usize];
            let mut c2 = GetConnector {
                connector_id: id,
                modes_ptr: modes.as_mut_ptr() as u64,
                count_modes: nm,
                encoders_ptr: encoders.as_mut_ptr() as u64,
                count_encoders: ne,
                ..GetConnector::default()
            };
            // SAFETY: the request is GETCONNECTOR's; the modes and encoders arrays hold
            // count_modes modes and count_encoders u32s and outlive the call; props are 0.
            unsafe { self.ioctl(IOCTL_MODE_GETCONNECTOR, &mut c2) }?;
            if c2.count_modes <= nm && c2.count_encoders == ne {
                modes.truncate(c2.count_modes as usize);
                return Ok(Connector {
                    id,
                    kind: c2.connector_type,
                    kind_id: c2.connector_type_id,
                    connected: c2.connection == CONNECTED,
                    encoder_id: c2.encoder_id,
                    encoders,
                    modes,
                });
            }
        }
        Err(io::Error::other("the connector's modes kept changing"))
    }

    /// The encoder's possible CRTCs (a bit per index in GETRESOURCES' list).
    pub fn encoder_crtcs(&self, id: u32) -> io::Result<u32> {
        let mut e = GetEncoder {
            encoder_id: id,
            ..GetEncoder::default()
        };
        // SAFETY: the request is GETENCODER's; the structure has no pointers.
        unsafe { self.ioctl(IOCTL_MODE_GETENCODER, &mut e) }?;
        Ok(e.possible_crtcs)
    }

    /// The CRTC's current mode, if it has one.
    pub fn crtc_mode(&self, id: u32) -> io::Result<Option<ModeInfo>> {
        let mut c = ModeCrtc {
            crtc_id: id,
            ..ModeCrtc::default()
        };
        // SAFETY: the request is GETCRTC's; count_connectors is 0, so set_connectors_ptr is
        // not read.
        unsafe { self.ioctl(IOCTL_MODE_GETCRTC, &mut c) }?;
        Ok((c.mode_valid != 0).then_some(c.mode))
    }

    pub fn plane_ids(&self) -> io::Result<Vec<u32>> {
        for _ in 0..4 {
            let mut r = GetPlaneRes::default();
            // SAFETY: the request is GETPLANERESOURCES'; count_planes is 0.
            unsafe { self.ioctl(IOCTL_MODE_GETPLANERESOURCES, &mut r) }?;
            let n = r.count_planes;
            let mut ids = vec![0u32; n as usize];
            let mut r2 = GetPlaneRes {
                plane_id_ptr: ids.as_mut_ptr() as u64,
                count_planes: n,
            };
            // SAFETY: the request is GETPLANERESOURCES'; `ids` holds count_planes u32s and
            // outlives the call.
            unsafe { self.ioctl(IOCTL_MODE_GETPLANERESOURCES, &mut r2) }?;
            if r2.count_planes == n {
                return Ok(ids);
            }
        }
        Err(io::Error::other("the card's planes kept changing"))
    }

    pub fn plane(&self, id: u32) -> io::Result<Plane> {
        let mut p = GetPlane {
            plane_id: id,
            ..GetPlane::default()
        };
        // SAFETY: the request is GETPLANE's; count_format_types is 0.
        unsafe { self.ioctl(IOCTL_MODE_GETPLANE, &mut p) }?;
        let n = p.count_format_types;
        let mut formats = vec![0u32; n as usize];
        let mut p2 = GetPlane {
            plane_id: id,
            format_type_ptr: formats.as_mut_ptr() as u64,
            count_format_types: n,
            ..GetPlane::default()
        };
        // SAFETY: the request is GETPLANE's; `formats` holds count_format_types u32s and
        // outlives the call.
        unsafe { self.ioctl(IOCTL_MODE_GETPLANE, &mut p2) }?;
        formats.truncate(p2.count_format_types.min(n) as usize);
        Ok(Plane {
            crtc_id: p2.crtc_id,
            possible_crtcs: p2.possible_crtcs,
            formats,
        })
    }

    /// An object's properties: (property id, current value).
    pub fn properties(&self, obj: u32, obj_type: u32) -> io::Result<Vec<(u32, u64)>> {
        for _ in 0..4 {
            let mut g = ObjGetProperties {
                obj_id: obj,
                obj_type,
                ..ObjGetProperties::default()
            };
            // SAFETY: the request is OBJ_GETPROPERTIES'; count_props is 0.
            unsafe { self.ioctl(IOCTL_MODE_OBJ_GETPROPERTIES, &mut g) }?;
            let n = g.count_props;
            let mut ids = vec![0u32; n as usize];
            let mut values = vec![0u64; n as usize];
            let mut g2 = ObjGetProperties {
                props_ptr: ids.as_mut_ptr() as u64,
                prop_values_ptr: values.as_mut_ptr() as u64,
                count_props: n,
                obj_id: obj,
                obj_type,
            };
            // SAFETY: the request is OBJ_GETPROPERTIES'; `ids` and `values` hold count_props
            // u32s and u64s and outlive the call.
            unsafe { self.ioctl(IOCTL_MODE_OBJ_GETPROPERTIES, &mut g2) }?;
            if g2.count_props == n {
                return Ok(ids.into_iter().zip(values).collect());
            }
        }
        Err(io::Error::other("the object's properties kept changing"))
    }

    pub fn property_name(&self, prop: u32) -> io::Result<String> {
        let mut p = GetProperty {
            prop_id: prop,
            ..GetProperty::default()
        };
        // SAFETY: the request is GETPROPERTY's; count_values and count_enum_blobs are 0, so
        // the kernel writes only the structure itself.
        unsafe { self.ioctl(IOCTL_MODE_GETPROPERTY, &mut p) }?;
        Ok(c_string(&p.name))
    }

    pub fn create_dumb(&self, width: u32, height: u32, bpp: u32) -> io::Result<Dumb> {
        let mut d = CreateDumb {
            width,
            height,
            bpp,
            ..CreateDumb::default()
        };
        // SAFETY: the request is CREATE_DUMB's; the structure has no pointers.
        unsafe { self.ioctl(IOCTL_MODE_CREATE_DUMB, &mut d) }?;
        Ok(Dumb {
            handle: d.handle,
            pitch: d.pitch,
            size: d.size,
        })
    }

    pub fn destroy_dumb(&self, handle: u32) -> io::Result<()> {
        let mut d = DestroyDumb { handle };
        // SAFETY: the request is DESTROY_DUMB's; the structure has no pointers.
        unsafe { self.ioctl(IOCTL_MODE_DESTROY_DUMB, &mut d) }
    }

    /// A dma-buf of the buffer `handle`, close-on-exec. Its file mode matters only to a CPU
    /// mapping, which nothing here makes; the GPU's import takes it as it is.
    pub fn export(&self, handle: u32) -> io::Result<OwnedFd> {
        let mut p = PrimeHandle {
            handle,
            flags: DRM_CLOEXEC,
            fd: -1,
        };
        // SAFETY: the request is PRIME_HANDLE_TO_FD's; the structure has no pointers.
        unsafe { self.ioctl(IOCTL_PRIME_HANDLE_TO_FD, &mut p) }?;
        if p.fd < 0 {
            return Err(io::Error::other("no fd from PRIME_HANDLE_TO_FD"));
        }
        // SAFETY: the kernel just installed `p.fd` as a new descriptor for this process,
        // owned by nobody else.
        Ok(unsafe { OwnedFd::from_raw_fd(p.fd) })
    }

    /// The handle on this card of the dma-buf `fd` (a GEM handle, closed by `gem_close`).
    pub fn import(&self, fd: BorrowedFd<'_>) -> io::Result<u32> {
        let mut p = PrimeHandle {
            handle: 0,
            flags: 0,
            fd: fd.as_raw_fd(),
        };
        // SAFETY: the request is PRIME_FD_TO_HANDLE's; the structure has no pointers, and
        // the fd is borrowed, so open for the call.
        unsafe { self.ioctl(IOCTL_PRIME_FD_TO_HANDLE, &mut p) }?;
        Ok(p.handle)
    }

    pub fn gem_close(&self, handle: u32) -> io::Result<()> {
        let mut g = GemClose { handle, pad: 0 };
        // SAFETY: the request is GEM_CLOSE's; the structure has no pointers.
        unsafe { self.ioctl(IOCTL_GEM_CLOSE, &mut g) }
    }

    /// A framebuffer of one plane, no modifier (linear).
    pub fn add_fb2(
        &self,
        size: (u32, u32),
        fourcc: u32,
        handle: u32,
        pitch: u32,
    ) -> io::Result<u32> {
        let mut f = FbCmd2 {
            width: size.0,
            height: size.1,
            pixel_format: fourcc,
            handles: [handle, 0, 0, 0],
            pitches: [pitch, 0, 0, 0],
            ..FbCmd2::default()
        };
        // SAFETY: the request is ADDFB2's; the structure has no pointers.
        unsafe { self.ioctl(IOCTL_MODE_ADDFB2, &mut f) }?;
        Ok(f.fb_id)
    }

    pub fn rm_fb(&self, fb: u32) -> io::Result<()> {
        let mut id = fb;
        // SAFETY: the request is RMFB's, whose argument is one u32.
        unsafe { self.ioctl(IOCTL_MODE_RMFB, &mut id) }
    }

    /// A property blob holding `mode` (for a CRTC's MODE_ID).
    pub fn mode_blob(&self, mode: &ModeInfo) -> io::Result<u32> {
        let mut b = CreateBlob {
            data: ptr::from_ref(mode) as u64,
            length: size_of::<ModeInfo>() as u32,
            blob_id: 0,
        };
        // SAFETY: the request is CREATEPROPBLOB's; `data` points at one ModeInfo (length
        // bytes, repr(C) as the kernel's struct) that outlives the call; the kernel copies it.
        unsafe { self.ioctl(IOCTL_MODE_CREATEPROPBLOB, &mut b) }?;
        Ok(b.blob_id)
    }

    pub fn destroy_blob(&self, blob: u32) -> io::Result<()> {
        let mut b = DestroyBlob { blob_id: blob };
        // SAFETY: the request is DESTROYPROPBLOB's; the structure has no pointers.
        unsafe { self.ioctl(IOCTL_MODE_DESTROYPROPBLOB, &mut b) }
    }

    /// An atomic commit (or a test of one, with `ATOMIC_TEST_ONLY`).
    pub fn atomic(&self, req: &AtomicArrays, flags: u32) -> io::Result<()> {
        let consistent = req.objs.len() == req.counts.len()
            && req.props.len() == req.values.len()
            && req.counts.iter().map(|&c| c as usize).sum::<usize>() == req.props.len();
        if !consistent {
            return Err(io::Error::other("inconsistent atomic request"));
        }
        let mut a = Atomic {
            flags,
            count_objs: req.objs.len() as u32,
            objs_ptr: req.objs.as_ptr() as u64,
            count_props_ptr: req.counts.as_ptr() as u64,
            props_ptr: req.props.as_ptr() as u64,
            prop_values_ptr: req.values.as_ptr() as u64,
            ..Atomic::default()
        };
        // SAFETY: the request is ATOMIC's; objs and counts hold count_objs entries, props
        // and values the sum of counts (checked above), all borrowed for the call; the kernel
        // only reads them.
        unsafe { self.ioctl(IOCTL_MODE_ATOMIC, &mut a) }
    }

    /// Reads pending events (flip completions) into `buf`; never blocks once poll said
    /// readable.
    pub fn read_events(&self, buf: &mut [u8]) -> io::Result<usize> {
        (&self.file).read(buf)
    }
}

/// The bytes before the first NUL, as text.
fn c_string(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structures_match_the_kernel_s_request_numbers() {
        // the numbers libdrm's headers give on a 64-bit target (aarch64 as x86_64)
        assert_eq!(IOCTL_VERSION, 0xc040_6400);
        assert_eq!(IOCTL_GEM_CLOSE, 0x4008_6409);
        assert_eq!(IOCTL_SET_CLIENT_CAP, 0x4010_640d);
        assert_eq!(IOCTL_PRIME_HANDLE_TO_FD, 0xc00c_642d);
        assert_eq!(IOCTL_PRIME_FD_TO_HANDLE, 0xc00c_642e);
        assert_eq!(IOCTL_MODE_GETRESOURCES, 0xc040_64a0);
        assert_eq!(IOCTL_MODE_GETCRTC, 0xc068_64a1);
        assert_eq!(IOCTL_MODE_GETENCODER, 0xc014_64a6);
        assert_eq!(IOCTL_MODE_GETCONNECTOR, 0xc050_64a7);
        assert_eq!(IOCTL_MODE_GETPROPERTY, 0xc040_64aa);
        assert_eq!(IOCTL_MODE_RMFB, 0xc004_64af);
        assert_eq!(IOCTL_MODE_CREATE_DUMB, 0xc020_64b2);
        assert_eq!(IOCTL_MODE_DESTROY_DUMB, 0xc004_64b4);
        assert_eq!(IOCTL_MODE_GETPLANERESOURCES, 0xc010_64b5);
        assert_eq!(IOCTL_MODE_GETPLANE, 0xc020_64b6);
        assert_eq!(IOCTL_MODE_ADDFB2, 0xc068_64b8);
        assert_eq!(IOCTL_MODE_OBJ_GETPROPERTIES, 0xc020_64b9);
        assert_eq!(IOCTL_MODE_ATOMIC, 0xc038_64bc);
        assert_eq!(IOCTL_MODE_CREATEPROPBLOB, 0xc010_64bd);
        assert_eq!(IOCTL_MODE_DESTROYPROPBLOB, 0xc004_64be);
        assert_eq!(size_of::<ModeInfo>(), 68);
    }

    #[test]
    fn c_strings_end_at_the_first_nul() {
        assert_eq!(c_string(b"vc4\0\0\0"), "vc4");
        assert_eq!(c_string(b"v3d"), "v3d");
        assert_eq!(c_string(b""), "");
    }
}
