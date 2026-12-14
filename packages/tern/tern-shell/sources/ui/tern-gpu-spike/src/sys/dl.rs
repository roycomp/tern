// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Binding module: shared libraries opened at run time (`dlopen`) and their functions found
//! by name (`dlsym`). Mesa is opened this way rather than linked so that the program starts,
//! and says in a result line what is missing, on an image without it.

use std::ffi::{CStr, c_void};
use std::ptr::NonNull;

/// A shared library, open for the rest of the process. Never closed: Mesa starts threads of
/// its own (the shader cache's writer) that may still run its code after the last EGL call,
/// and unloading the code under them would crash the process at its end.
pub struct Library {
    handle: NonNull<c_void>,
}

impl Library {
    /// Opens `name` (a soname, found the dynamic linker's way), resolving every symbol now.
    pub fn open(name: &CStr) -> Result<Library, String> {
        // SAFETY: `name` is NUL-terminated and outlives the call. Opening runs the library's
        // constructors; Mesa's libEGL, libGLESv2 and libgbm (and what they need) are built to
        // be loaded by a running program, which is how every GL program loads its driver.
        let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        match NonNull::new(handle) {
            Some(handle) => Ok(Library { handle }),
            None => Err(format!(
                "dlopen {}: {}",
                name.to_string_lossy(),
                last_error()
            )),
        }
    }

    /// The address of the symbol `name`, if the library (or one it needs) defines it.
    pub fn symbol(&self, name: &CStr) -> Option<NonNull<c_void>> {
        // SAFETY: `handle` came from dlopen and is never closed; `name` is NUL-terminated.
        NonNull::new(unsafe { libc::dlsym(self.handle.as_ptr(), name.as_ptr()) })
    }
}

/// The dynamic linker's last error on this thread, copied at once.
fn last_error() -> String {
    // SAFETY: dlerror takes no argument and returns NULL or a NUL-terminated string the C
    // library owns until the next dl* call on this thread; it is copied before any.
    let p = unsafe { libc::dlerror() };
    if p.is_null() {
        return "unknown error".to_string();
    }
    // SAFETY: `p` is non-null and NUL-terminated (above), and read before any other dl* call.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}
