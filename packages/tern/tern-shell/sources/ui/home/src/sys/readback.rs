// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Binding module: a frame read back from the GPU (`glReadPixels`, GLES 3.0), for the build
//! machine's screenshot only (`crate::shot`); never on the box's frames, which are rendered
//! into the core's buffers and never read (ADR-0012: a read costs a full-frame copy).
//! Prototype and constants: `GLES3/gl3.h` as Mesa 26.3.1 installs it.
//!
//! Sound for the reason the spike's `gl` module gives: a [`Readback`] holds the [`Gl`], so the
//! context is current on this thread for every call, and the pointer passed is a buffer of
//! the exact size GL writes.

use std::ffi::c_void;
use std::rc::Rc;

use super::egl::Egl;
use super::gl::Gl;

type GLenum = u32;
type GLint = i32;
type GLsizei = i32;

const RGBA: GLenum = 0x1908;
const UNSIGNED_BYTE: GLenum = 0x1401;
const PACK_ALIGNMENT: GLenum = 0x0D05;

functions! {
    /// glReadPixels and the pack alignment (GLES3/gl3.h), libGLESv2's exports.
    struct ReadFns {
        glReadPixels = c"glReadPixels":
            fn(GLint, GLint, GLsizei, GLsizei, GLenum, GLenum, *mut std::ffi::c_void);
        glPixelStorei = c"glPixelStorei": fn(GLenum, GLint);
    }
}

/// Reads the bound framebuffer.
pub struct Readback {
    f: ReadFns,
    _gl: Rc<Gl>,
}

impl Readback {
    pub fn load(egl: &Egl, gl: &Rc<Gl>) -> Result<Readback, String> {
        Ok(Readback {
            f: ReadFns::load(&|n| egl.gl_symbol(n))?,
            _gl: Rc::clone(gl),
        })
    }

    /// The bound framebuffer's pixels from (0, 0), `width` × `height`, RGBA8, rows from
    /// window row 0 (the frame's top here).
    pub fn rgba(&self, width: u32, height: u32) -> Result<Vec<u8>, String> {
        let (w, h) = (
            GLsizei::try_from(width).map_err(|_| "too wide")?,
            GLsizei::try_from(height).map_err(|_| "too tall")?,
        );
        let mut out = vec![0u8; width as usize * height as usize * 4];
        // SAFETY: the context is current on this thread (`_gl` holds it, module doc); `out`
        // holds width × height × 4 bytes, exactly what GL writes for RGBA/UNSIGNED_BYTE rows
        // packed with alignment 1, and is alive and unaliased for the call.
        unsafe {
            (self.f.glPixelStorei)(PACK_ALIGNMENT, 1);
            (self.f.glReadPixels)(
                0,
                0,
                w,
                h,
                RGBA,
                UNSIGNED_BYTE,
                out.as_mut_ptr().cast::<c_void>(),
            );
        }
        Ok(out)
    }
}
