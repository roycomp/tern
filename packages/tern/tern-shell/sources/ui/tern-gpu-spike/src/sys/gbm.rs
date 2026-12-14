// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Binding module: GBM (Mesa's libgbm, opened at run time): a device on a DRM fd, for an EGL
//! display on the KMS card, and one linear buffer on the render node, to see whether the KMS
//! card takes it. Prototypes and constants: Mesa 26.3.1's `gbm.h`.

use std::ffi::{c_char, c_int, c_void};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::ptr::NonNull;
use std::rc::Rc;

use super::dl::Library;
use super::egl::static_str;

const GBM_BO_USE_RENDERING: u32 = 1 << 2;
const GBM_BO_USE_LINEAR: u32 = 1 << 4;

functions! {
    /// gbm.h
    struct Fns {
        gbm_create_device = c"gbm_create_device": fn(c_int) -> *mut c_void;
        gbm_device_destroy = c"gbm_device_destroy": fn(*mut c_void);
        gbm_device_get_backend_name = c"gbm_device_get_backend_name": fn(*mut c_void) -> *const c_char;
        gbm_bo_create = c"gbm_bo_create": fn(*mut c_void, u32, u32, u32, u32) -> *mut c_void;
        gbm_bo_get_fd = c"gbm_bo_get_fd": fn(*mut c_void) -> c_int;
        gbm_bo_get_stride = c"gbm_bo_get_stride": fn(*mut c_void) -> u32;
        gbm_bo_get_modifier = c"gbm_bo_get_modifier": fn(*mut c_void) -> u64;
        gbm_bo_destroy = c"gbm_bo_destroy": fn(*mut c_void);
    }
}

/// libgbm, open.
pub struct Gbm {
    f: Fns,
    _lib: Library,
}

impl Gbm {
    pub fn load() -> Result<Rc<Gbm>, String> {
        let lib = Library::open(c"libgbm.so.1")?;
        let f = Fns::load(&|n| lib.symbol(n))?;
        Ok(Rc::new(Gbm { f, _lib: lib }))
    }
}

/// A GBM device on its own duplicate of a DRM fd (gbm doesn't own the fd it is given, and
/// the fd must outlive the device).
pub struct Device {
    gbm: Rc<Gbm>,
    dev: NonNull<c_void>,
    _fd: OwnedFd,
}

impl Device {
    pub fn create(gbm: &Rc<Gbm>, fd: BorrowedFd<'_>) -> Result<Rc<Device>, String> {
        let fd = fd
            .try_clone_to_owned()
            .map_err(|e| format!("dup of the DRM fd: {e}"))?;
        // SAFETY: `fd` is an open DRM fd owned by the device it makes, so it outlives it.
        let dev = unsafe { (gbm.f.gbm_create_device)(fd.as_raw_fd()) };
        let dev = NonNull::new(dev).ok_or("gbm_create_device failed")?;
        Ok(Rc::new(Device {
            gbm: Rc::clone(gbm),
            dev,
            _fd: fd,
        }))
    }

    pub fn backend(&self) -> String {
        // SAFETY: the device is live; the result is a static NUL-terminated string or NULL.
        static_str(unsafe { (self.gbm.f.gbm_device_get_backend_name)(self.dev.as_ptr()) })
    }

    pub(super) fn raw(&self) -> *mut c_void {
        self.dev.as_ptr()
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: the device is live and nothing uses it after (buffers and EGL displays hold
        // it, so they are gone).
        unsafe { (self.gbm.f.gbm_device_destroy)(self.dev.as_ptr()) };
    }
}

/// A buffer object, linear, for rendering.
pub struct Bo {
    dev: Rc<Device>,
    bo: NonNull<c_void>,
}

impl Bo {
    pub fn linear(dev: &Rc<Device>, size: (u32, u32), fourcc: u32) -> Result<Bo, String> {
        // SAFETY: the device is live; the arguments are plain values.
        let bo = unsafe {
            (dev.gbm.f.gbm_bo_create)(
                dev.dev.as_ptr(),
                size.0,
                size.1,
                fourcc,
                GBM_BO_USE_LINEAR | GBM_BO_USE_RENDERING,
            )
        };
        let bo = NonNull::new(bo).ok_or("gbm_bo_create failed")?;
        Ok(Bo {
            dev: Rc::clone(dev),
            bo,
        })
    }

    pub fn stride(&self) -> u32 {
        // SAFETY: the buffer is live.
        unsafe { (self.dev.gbm.f.gbm_bo_get_stride)(self.bo.as_ptr()) }
    }

    pub fn modifier(&self) -> u64 {
        // SAFETY: the buffer is live.
        unsafe { (self.dev.gbm.f.gbm_bo_get_modifier)(self.bo.as_ptr()) }
    }

    /// A new dma-buf fd of the buffer, owned by the caller.
    pub fn export(&self) -> Result<OwnedFd, String> {
        // SAFETY: the buffer is live; gbm_bo_get_fd returns a new fd the caller owns, or -1.
        let fd = unsafe { (self.dev.gbm.f.gbm_bo_get_fd)(self.bo.as_ptr()) };
        if fd < 0 {
            return Err("gbm_bo_get_fd failed".to_string());
        }
        // SAFETY: `fd` is a new descriptor owned by nobody else (gbm.h: "the caller owns it").
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }
}

impl Drop for Bo {
    fn drop(&mut self) {
        // SAFETY: the buffer is live and not used after.
        unsafe { (self.dev.gbm.f.gbm_bo_destroy)(self.bo.as_ptr()) };
    }
}
