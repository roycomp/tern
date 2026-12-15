// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The `functions!` macro the binding modules declare their C function tables with (shared
//! with the probe front end, `ui/probe`, which includes this file by path).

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
