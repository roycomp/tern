// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What the probe asks of the GPU, apart from how ([`Painter`]): the GL painter
//! (`crate::gles`) on the box, a painter that draws nothing where there is no GL
//! ([`NoGl`]), and the tests' own. Everything the probe decides (when to draw, with what,
//! what to submit and give back) is in `crate::probe`, which never makes a GL call.

use std::os::fd::OwnedFd;

use tern_api::plane::gpu::{BufferId, BufferSet};
use tern_api::plane::tap::TapFrame;

/// The precision of the glass's own targets (the 1/4-size copy, its blur).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Precision {
    Rgba8,
    Rgba16f,
}

/// What the glass blurs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backdrop {
    /// A still picture, drawn and blurred once (per precision).
    Still,
    /// The video tap's picture: drawn into the 1/4-size copy and blurred at each new picture
    /// tapped; between them, the last blur is used again.
    Video,
}

/// One frame: the glass panels over the blurred backdrop, into a lent buffer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Job {
    /// Seconds since the probe began drawing: the panels' drift.
    pub t: f64,
    pub precision: Precision,
    pub backdrop: Backdrop,
    /// The tap imported last ([`Painter::import_tap`]) is drawn into the 1/4-size copy and
    /// blurred in this frame.
    pub tap: bool,
    /// A deliberately slow frame: a full-frame pass looping this many times before the glass.
    pub heavy: Option<u32>,
    /// A fence for the frame: none means the frame is submitted while the GPU may still be
    /// rendering it (only flushed).
    pub fence: bool,
}

/// What came of a frame's GL work.
#[derive(Debug, Default)]
pub struct Rendered {
    /// Signals when the GPU has finished the frame (`Job::fence`).
    pub fence: Option<OwnedFd>,
    /// Signals when the GPU has finished reading the tap (`Job::tap`): for `untap`.
    pub tap_fence: Option<OwnedFd>,
    /// Issuing the GL calls, on the CPU.
    pub cpu_ms: f64,
    /// A GL error raised while drawing it (the first).
    pub gl_error: Option<u32>,
}

/// What came of importing a tapped picture: each step's outcome, in words for the journal.
#[derive(Clone, Debug, PartialEq)]
pub struct TapImport {
    /// The picture as an EGLImage (`EGL_LINUX_DMA_BUF_EXT`, its planes and modifier).
    pub image: Result<(), String>,
    /// The image as an external texture (`samplerExternalOES`): what the probe draws with.
    pub external: Result<(), String>,
    /// The image as a 2D texture, tried on the first import only (none after).
    pub texture_2d: Option<Result<(), String>>,
    /// The import's CPU time.
    pub cpu_ms: f64,
}

impl TapImport {
    /// Whether the picture can be drawn.
    pub fn usable(&self) -> bool {
        self.image.is_ok() && self.external.is_ok()
    }
}

/// The GPU side of the probe. Every call is on the thread that made it (the `ui` thread).
pub trait Painter {
    /// Whether it can draw at all (GL is there).
    fn can_draw(&self) -> bool;

    /// Imports a lent set's buffers as render targets; their descriptors are closed after.
    fn import_set(&mut self, set: BufferSet) -> Result<(), String>;

    /// Drops every import of the set (revoked, or the end).
    fn drop_set(&mut self);

    /// Imports a tapped picture, in place of the one before; its descriptors are closed
    /// after.
    fn import_tap(&mut self, frame: TapFrame, first: bool) -> TapImport;

    /// Drops the tapped picture's import (given back, or revoked).
    fn drop_tap(&mut self);

    /// Draws a frame into `buffer`; `tag` names it for its GPU time.
    fn render(&mut self, buffer: BufferId, job: &Job, tag: u64) -> Result<Rendered, String>;

    /// The GPU times of frames that have finished since the last call: (tag, ms).
    fn gpu_times(&mut self) -> Vec<(u64, f64)>;
}

/// The painter where there is no GL: it draws nothing, so the probe submits nothing, and
/// still plays, taps and measures what the core says.
pub struct NoGl;

impl Painter for NoGl {
    fn can_draw(&self) -> bool {
        false
    }

    fn import_set(&mut self, set: BufferSet) -> Result<(), String> {
        drop(set);
        Ok(())
    }

    fn drop_set(&mut self) {}

    fn import_tap(&mut self, frame: TapFrame, first: bool) -> TapImport {
        drop(frame);
        let no = || Err("no GL".to_string());
        TapImport {
            image: no(),
            external: no(),
            texture_2d: first.then(no),
            cpu_ms: 0.0,
        }
    }

    fn drop_tap(&mut self) {}

    fn render(&mut self, _: BufferId, _: &Job, _: u64) -> Result<Rendered, String> {
        Err("no GL".to_string())
    }

    fn gpu_times(&mut self) -> Vec<(u64, f64)> {
        Vec::new()
    }
}
