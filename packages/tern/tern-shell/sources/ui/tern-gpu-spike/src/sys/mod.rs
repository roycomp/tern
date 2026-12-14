// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The binding modules: the only `unsafe` code of the program (the crate root denies it
//! elsewhere), each block with its `// SAFETY:` reason, behind safe types the rest uses.
//!
//! - `dl`: Mesa's libraries opened at run time, their functions found by name;
//! - `egl`, `gl`, `gbm`: EGL 1.5 with the extensions ADR-0012 relies on, GLES 3.0 (and the
//!   timer and EGLImage extensions), GBM;
//! - `drm`: the few DRM ioctls the display path needs, from the kernel's uapi headers;
//! - `os`: poll, the monotonic clock, `_exit`.
//!
//! Threads: everything here runs on the main thread. The GL context is made current there
//! when it is created and stays current until it is dropped ([`egl::Context`]); every GL
//! object holds the context through [`gl::Gl`], which is neither `Send` nor `Sync`, so no GL
//! call can come from another thread. The watchdog thread calls [`os::exit_now`] only.
//!
//! Sources of truth for every constant and prototype: Khronos' headers as Mesa 26.3.1
//! installs them in the toolchain's sysroot (`EGL/egl.h`, `EGL/eglext.h`, `GLES3/gl3.h`,
//! `GLES2/gl2ext.h`), Mesa's `gbm.h`, and Linux 6.18's `include/uapi/drm/drm.h` and
//! `drm_mode.h` (paths in docs/logs/2026-12-14-gpu-spike-phase1.md).

/// Declares a table of C functions found by name at run time: one field per function, its
/// type the prototype from the header the table cites, and `load`, which finds them all or
/// names the first one missing.
macro_rules! functions {
    (
        $(#[$meta:meta])*
        struct $table:ident {
            $($field:ident = $sym:literal: fn($($arg:ty),* $(,)?) $(-> $ret:ty)?;)*
        }
    ) => {
        $(#[$meta])*
        #[allow(non_snake_case)]
        struct $table {
            $($field: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
        }

        impl $table {
            fn load(
                find: &dyn Fn(&std::ffi::CStr) -> Option<std::ptr::NonNull<std::ffi::c_void>>,
            ) -> Result<Self, String> {
                Ok(Self {
                    $($field: {
                        let name: &std::ffi::CStr = $sym;
                        let p = find(name)
                            .ok_or_else(|| format!("no {}", name.to_string_lossy()))?;
                        // SAFETY: `p` is the address of the C function named `$sym`, found
                        // by that name in the library (or by eglGetProcAddress); its
                        // prototype in the header the table cites is the signature written
                        // here. A data pointer and a function pointer have the same size
                        // and representation on Linux's targets.
                        unsafe {
                            std::mem::transmute::<
                                *mut std::ffi::c_void,
                                unsafe extern "C" fn($($arg),*) $(-> $ret)?,
                            >(p.as_ptr())
                        }
                    },)*
                })
            }
        }
    };
}

pub mod dl;
pub mod drm;
pub mod egl;
pub mod gbm;
pub mod gl;
pub mod os;
