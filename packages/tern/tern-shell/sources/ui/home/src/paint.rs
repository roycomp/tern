// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What Home asks of the GPU, apart from how ([`Painter`]): the GL renderer (`crate::render`)
//! on the box, a painter that draws nothing where there is no GL ([`NoGl`]), and the tests'
//! own. Everything Home decides (what to draw, when, which buffer, what to submit) is in
//! `crate::front`, which never makes a GL call.

use std::os::fd::OwnedFd;

use tern_api::library::Image;
use tern_api::plane::gpu::{BufferId, BufferSet};

use crate::prepare::Prepared;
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
    /// What it asked of the GPU (the debug overlay's).
    pub stats: FrameStats,
}

/// What a frame asked of the GPU, counted as it was drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameStats {
    /// Draw calls, the blur's and the captures' passes included.
    pub draw_calls: u32,
    /// Shapes drawn into the frame (not counting the captures' redraws).
    pub shapes: u32,
    /// Pieces of glass among them.
    pub glass: u32,
    /// Captures made again (`crate::levels`).
    pub captures: u32,
    /// Blur passes (the sheets' blurred copies, the captures').
    pub blur_passes: u32,
    /// Sheets' blurred copies made, the ground's level 0 laid again (`crate::ground`).
    pub sheets: u32,
    /// Draw calls not drawn: laid from the copy of the frame's still part (`crate::still`).
    pub kept: u32,
    /// Bytes of the renderer's own textures (its targets, the sheets' copies), the pictures
    /// apart.
    pub target_bytes: u64,
}

/// The GPU's time for a frame (ms): all of it, and where the overlay asks for it, by pass.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuTime {
    pub total: f64,
    /// The renderer's CPU time inside `total`, where the GPU's timer holds it (on the box
    /// it does: `crate::pace`).
    pub cpu: f64,
    pub passes: Option<Passes>,
}

/// A frame's GPU time by pass (ms): the ground (the generated background, the sheets'
/// blurred copies, level 0), the captures, the frame itself.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Passes {
    pub ground: f64,
    pub captures: f64,
    pub frame: f64,
}

/// The GPU side of Home. Every call is on the thread that made it (the `ui` thread).
pub trait Painter {
    /// Whether it can draw at all (GL is there).
    fn can_draw(&self) -> bool;

    /// Imports a lent set's buffers as render targets; their descriptors are closed after.
    fn import_set(&mut self, set: BufferSet) -> Result<(), String>;

    /// Drops every import of the set (revoked, or the end).
    fn drop_set(&mut self);

    /// Draws `scene` into `buffer`. The scene is as it came when this returns: it is lent
    /// so that a painter that draws it with a part made anew (`crate::render`, a backdrop
    /// held twice held once) need not copy the rest.
    fn render(&mut self, buffer: BufferId, scene: &mut Scene) -> Result<Rendered, String>;

    /// The GPU times of frames finished since the last call; never waits.
    fn gpu_times(&mut self) -> Vec<GpuTime>;

    /// Nothing moves, and `scene` is what the last frame drew: what the painter can make
    /// ready for the next move now (the still part's copy, `crate::still`). Called once a
    /// rest.
    fn at_rest(&mut self, scene: &Scene) -> Result<(), String> {
        let _ = scene;
        Ok(())
    }

    /// With nothing to draw: one more program made ready that no frame has needed yet (the
    /// other curves' of the output, `crate::render`), so that the first frame through it
    /// compiles nothing. True while more remain; a key pressed meanwhile waits for the one
    /// being made.
    fn warm_more(&mut self) -> bool {
        false
    }

    /// With nothing to draw, `scene` being the frame that shows and a pane may turn over it
    /// (`scene::Turn`): one more thing made ready for that turn (the candidate `once`,
    /// `crate::once`). True while more remains. Nothing in what ships.
    fn turn_ahead(&mut self, scene: &Scene) -> Result<bool, String> {
        let _ = scene;
        Ok(false)
    }

    /// What the painter has to say since the last call, for the journal (a program a frame
    /// had to make, one that can't be made): each a line's body.
    fn take_lines(&mut self) -> Vec<String> {
        Vec::new()
    }

    /// Whether to time each frame by pass (the overlay's breakdown: a little more for the
    /// GPU to do, so only while it shows).
    fn time_passes(&mut self, on: bool) {
        let _ = on;
    }

    /// A library picture (premultiplied RGBA) made texture `tex` (`crate::pictures`), with
    /// what was worked out of its pixels beforehand (`crate::prepare`): whether it is
    /// opaque, and a logo's shadow, which goes to the GPU in the same call.
    fn upload(&mut self, tex: u32, image: &Image, prepared: &Prepared) -> Result<(), String>;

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

    fn render(&mut self, _: BufferId, _: &mut Scene) -> Result<Rendered, String> {
        Err("no GL".to_string())
    }

    fn gpu_times(&mut self) -> Vec<GpuTime> {
        Vec::new()
    }

    fn upload(&mut self, _: u32, _: &Image, _: &Prepared) -> Result<(), String> {
        Err("no GL".to_string())
    }

    fn free(&mut self, _: u32) {}
}
