// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What Home asks of the GPU, apart from how ([`Painter`]): the GL renderer (`crate::render`)
//! on the box, a painter that draws nothing where there is no GL ([`NoGl`]), and the tests'
//! own. Everything Home decides (what to draw, when, which buffer, what to submit) is in
//! `crate::front`, which never makes a GL call.

use std::os::fd::OwnedFd;

use tern_api::library::Image;
use tern_api::plane::gpu::{BufferId, BufferSet};

use crate::scene::Scene;

/// What came of a frame's GL work.
#[derive(Debug, Default)]
pub struct Rendered {
    /// Signals when the GPU has finished the frame.
    pub fence: Option<OwnedFd>,
    /// Issuing the GL calls, on the CPU.
    pub cpu_ms: f64,
    /// A GL error raised while drawing it (the first).
    pub gl_error: Option<u32>,
}

/// The GPU side of Home. Every call is on the thread that made it (the `ui` thread).
pub trait Painter {
    /// Whether it can draw at all (GL is there).
    fn can_draw(&self) -> bool;

    /// Imports a lent set's buffers as render targets; their descriptors are closed after.
    fn import_set(&mut self, set: BufferSet) -> Result<(), String>;

    /// Drops every import of the set (revoked, or the end).
    fn drop_set(&mut self);

    /// Draws `scene` into `buffer`.
    fn render(&mut self, buffer: BufferId, scene: &Scene) -> Result<Rendered, String>;

    /// The GPU times (ms) of frames finished since the last call; never waits.
    fn gpu_times(&mut self) -> Vec<f64>;

    /// A library picture (premultiplied RGBA) made texture `tex` (`crate::pictures`).
    fn upload(&mut self, tex: u32, image: &Image) -> Result<(), String>;

    /// Texture `tex` let go (none of that number: nothing).
    fn free(&mut self, tex: u32);
}

/// The painter where there is no GL: it draws nothing, so nothing is submitted; Home still
/// follows the keys and plays files.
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

    fn render(&mut self, _: BufferId, _: &Scene) -> Result<Rendered, String> {
        Err("no GL".to_string())
    }

    fn gpu_times(&mut self) -> Vec<f64> {
        Vec::new()
    }

    fn upload(&mut self, _: u32, _: &Image) -> Result<(), String> {
        Err("no GL".to_string())
    }

    fn free(&mut self, _: u32) {}
}
