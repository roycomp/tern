// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The binding modules, the crate's only `unsafe` code (the crate root denies it elsewhere):
//! the GPU spike's own (`ui/tern-gpu-spike/src/sys/`), included by path as the probe includes
//! them, so the programs use one set of EGL, GLES and GBM bindings, each block with its
//! `// SAFETY:` reason, behind the safe types the rest uses; and Home's one addition,
//! `readback` (a frame read back for the build machine's screenshot). No DRM: Home opens no
//! device; the core owns the display (ADR-0011).
//!
//! - `dl`: Mesa's libraries opened at run time, their functions found by name;
//! - `egl`, `gl`: EGL 1.5 (surfaceless, dma-buf import, native fences), GLES 3.0 with
//!   EGLImage targets and timer queries;
//! - `gbm`: needed by `egl`'s GBM display, unused here;
//! - `readback`: `glReadPixels`, for the screenshot only.
//!
//! Threads: the GL context is made current on the `ui` thread, where the core runs the front
//! end, when Home starts, and stays current there until it is dropped at the end of `run`
//! ([`egl::Context`]); every GL object holds the context through [`gl::Gl`], which is neither
//! `Send` nor `Sync`, so no GL call can come from another thread. The screenshot
//! (`crate::shot`) makes its own context on the thread that calls it, the same way.

#[macro_use]
#[path = "../../../tern-gpu-spike/src/sys/functions.rs"]
mod functions;

#[path = "../../../tern-gpu-spike/src/sys/dl.rs"]
pub mod dl;
#[path = "../../../tern-gpu-spike/src/sys/egl.rs"]
pub mod egl;
#[path = "../../../tern-gpu-spike/src/sys/gbm.rs"]
pub mod gbm;
#[path = "../../../tern-gpu-spike/src/sys/gl.rs"]
pub mod gl;
pub mod readback;
