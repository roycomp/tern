// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The GL renderer, the only GL user besides the bindings: EGL surfaceless (Mesa's render
//! node, V3D's on the Pi 5; the core owns the display, so Home opens no DRM node), a GLES 3
//! context current on the `ui` thread, the lent buffers imported once each as render targets,
//! and a frame:
//!
//! 1. once, and again only when the frost changes (a key in Settings) or its targets are
//!    lost: the background drawn at a quarter of the frame's size and blurred as the frost
//!    says (`crate::frost::BlurPlan`: the dual filter, the spike's down passes and Home's own
//!    up pass, down to 1/16 and back up to 1/4 at most, fewer passes for less frost, never
//!    more): what the glass samples. The background never moves, so this is ADR-0012's
//!    "glass over a still backdrop" (4.5 ms measured), never a blur a frame. Glass over
//!    playing video plugs in here: the tapped picture drawn into the quarter-size target in
//!    place of the background, as the probe does (`ui/probe/src/gles.rs`), and blurred at each
//!    new picture; v1 draws its glass over video as the design's still fallback instead.
//! 2. into the lent buffer: the background (or transparent while a file plays), then each
//!    layer's shapes and its glyphs, blended premultiplied.
//!
//! Each frame is timed on the GPU (a timer query, read when it is ready, never waited for)
//! and ends with a native fence for the core.

use std::collections::VecDeque;
use std::os::fd::AsFd;
use std::rc::Rc;
use std::time::Instant;

use tern_api::plane::Transfer;
use tern_api::plane::gpu::{BufferId, BufferSet};

use crate::frost::blur_plan;
use crate::glass;
use crate::paint::{Painter, Rendered};
use crate::scene::{
    Backdrop, GLYPH_ATTRIBUTES, Layer, SHAPE_ATTRIBUTES, Scene, VIEW_H, VIEW_W, glyph_vertices,
    shape_vertices,
};
use crate::shaders;
use crate::sys::egl::{Context, Display, DmaPlane, Egl};
use crate::sys::gl::{
    self, Framebuffer, Gl, Mesh, Program, Query, Renderbuffer, TexFormat, Texture, Uniform,
};
use crate::sys::readback::Readback;
use crate::text::Fonts;

/// Timer queries kept for frames whose time hasn't come back yet.
const QUERIES: usize = 8;
const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
const CLEAR: [f32; 4] = [0.0; 4];
/// The blur's up passes reach half a source texel (the spike's phase 1 step).
const UP_STEP: f32 = 0.5;

/// A program and the uniforms Home sets.
struct Prog {
    program: Program,
    view: Uniform,
    fb: Uniform,
    transfer: Uniform,
    alpha: Uniform,
    fade: Uniform,
    step: Uniform,
    weight: Uniform,
    frost: Uniform,
}

impl Prog {
    fn build(
        gl: &Rc<Gl>,
        name: &str,
        vs: &str,
        fs: &str,
        samplers: &[&str],
    ) -> Result<Prog, String> {
        let program =
            Program::build(gl, vs, fs, samplers).map_err(|e| format!("{name} shader: {e}"))?;
        Ok(Prog {
            view: program.uniform("u_view"),
            fb: program.uniform("u_fb"),
            transfer: program.uniform("u_transfer"),
            alpha: program.uniform("u_alpha"),
            fade: program.uniform("u_fade"),
            step: program.uniform("u_step"),
            weight: program.uniform("u_weight"),
            frost: program.uniform("u_frost"),
            program,
        })
    }
}

/// A texture and the framebuffer drawing into it.
struct Target {
    tex: Texture,
    fbo: Framebuffer,
}

impl Target {
    fn new(gl: &Rc<Gl>, size: (u32, u32), format: TexFormat) -> Result<Target, String> {
        let tex = Texture::new(gl, size, format)?;
        let fbo = Framebuffer::of_texture(gl, &tex)
            .map_err(|e| format!("{} {}x{}: {e}", format.name(), size.0, size.1))?;
        Ok(Target { tex, fbo })
    }
}

/// The blurred background: the quarter-size background, 1/8 and 1/16 going down; coming back
/// up each pass writes into the level it reaches, so the quarter-size target ends holding
/// what the glass samples.
struct Blur {
    quarter: Target,
    eighth: Target,
    sixteenth: Target,
    format: TexFormat,
    /// The frost it was made for.
    frost: f32,
}

impl Blur {
    fn new(gl: &Rc<Gl>) -> Result<Blur, String> {
        let make = |format: TexFormat| -> Result<Blur, String> {
            let (w, h) = (VIEW_W as u32, VIEW_H as u32);
            let size = |d: u32| (w.div_ceil(d), h.div_ceil(d));
            Ok(Blur {
                quarter: Target::new(gl, size(4), format)?,
                eighth: Target::new(gl, size(8), format)?,
                sixteenth: Target::new(gl, size(16), format)?,
                format,
                frost: f32::NAN,
            })
        };
        // 16-bit float keeps the dark gradients from banding; 8-bit where it can't be drawn
        make(TexFormat::Rgba16f).or_else(|_| make(TexFormat::Rgba8))
    }
}

/// A lent buffer, imported: the render target over its dma-buf.
struct Slot {
    id: BufferId,
    fbo: Framebuffer,
    _rb: Renderbuffer,
}

pub struct Renderer {
    display: Rc<Display>,
    gl: Rc<Gl>,
    background: Prog,
    shape: Prog,
    text: Prog,
    down: Prog,
    up: Prog,
    atlas: Texture,
    shape_meshes: Vec<Mesh>,
    glyph_meshes: Vec<Mesh>,
    scratch: Vec<f32>,
    blur: Option<Blur>,
    slots: Vec<Slot>,
    free_queries: Vec<Query>,
    pending: VecDeque<Query>,
}

impl Renderer {
    /// The GL stack on this thread, the programs and the text's atlas; the lines saying what
    /// it is. Fails without Mesa (the build machine's tests, an image without it) or without
    /// what Home needs.
    pub fn new(fonts: &Fonts) -> Result<(Renderer, Vec<String>), String> {
        let egl = Egl::load()?;
        let display = Display::surfaceless(&egl)?;
        let ctx: Rc<Context> = Context::create_current(&display)?;
        let gl = Gl::load(&ctx)?;
        let t0 = Instant::now();
        let build = |name: &str, vs: &str, fs: &str, samplers: &[&str]| {
            Prog::build(&gl, name, vs, fs, samplers)
        };
        let background = build("background", glass::FULL_VS, shaders::BACKGROUND_FS, &[])?;
        let shape = build("shape", shaders::SHAPE_VS, shaders::SHAPE_FS, &["u_blur"])?;
        let text = build("text", shaders::TEXT_VS, shaders::TEXT_FS, &["u_atlas"])?;
        let down = build("blur down", glass::FULL_VS, glass::DOWN_FS, &["u_src"])?;
        let up = build("blur up", glass::FULL_VS, shaders::UP_FS, &["u_src"])?;
        let compiled = t0.elapsed().as_secs_f64() * 1000.0;
        let atlas = Texture::with_pixels(
            &gl,
            (fonts.atlas.width, fonts.atlas.height),
            &fonts.atlas.pixels,
        )
        .map_err(|e| format!("the text's atlas: {e}"))?;
        let mut lines = vec![format!(
            "gl: EGL {}.{} surfaceless, {}, renderer {}; 5 programs in {compiled:.1} ms; \
             timer queries {}; native fences {}",
            display.version.0,
            display.version.1,
            gl.string(gl::VERSION),
            gl.string(gl::RENDERER),
            if gl.has_timer() { "yes" } else { "no" },
            if display.has("EGL_ANDROID_native_fence_sync") {
                "yes"
            } else {
                "no"
            },
        )];
        let mut r = Renderer {
            background,
            shape,
            text,
            down,
            up,
            atlas,
            shape_meshes: Vec::new(),
            glyph_meshes: Vec::new(),
            scratch: Vec::new(),
            blur: None,
            slots: Vec::new(),
            free_queries: Vec::new(),
            pending: VecDeque::new(),
            display,
            gl,
        };
        // the setting's default; the first frame makes it again if the frost differs
        r.ensure_blur(f32::from(crate::frost::DEFAULT_PERCENT) / 100.0)?;
        lines.push(format!(
            "the background blurred into {} targets (again only when the frost changes)",
            r.blur.as_ref().map_or("no", |b| b.format.name())
        ));
        Ok((r, lines))
    }

    /// `src` filtered into all of `dst`, the taps `step` source texels apart. With a
    /// `weight` under 1 (an up pass), blended over what `dst` held by that much.
    fn pass(&self, prog: &Prog, src: &Texture, dst: &Target, step: f32, weight: f32) {
        dst.fbo.bind();
        let blend = weight < 1.0;
        if blend {
            self.gl.blend(true);
        } else {
            self.gl.clear(BLACK);
        }
        prog.program.bind();
        prog.program.set_vec2(
            prog.step,
            step / src.width.max(1) as f32,
            step / src.height.max(1) as f32,
        );
        prog.program.set_float(prog.weight, weight.clamp(0.0, 1.0));
        src.bind();
        self.gl.draw_fullscreen();
        if blend {
            self.gl.blend(false);
        }
    }

    /// The blurred background for `frost`, made again only when the frost changed.
    fn ensure_blur(&mut self, frost: f32) -> Result<(), String> {
        if self.blur.as_ref().is_some_and(|b| b.frost == frost) {
            return Ok(());
        }
        let b = match self.blur.take() {
            Some(b) => b,
            None => Blur::new(&self.gl)?,
        };
        b.quarter.fbo.bind_invalidated();
        self.background.program.bind();
        // the blur keeps sRGB values: the glass puts them through the output's curve
        self.background.program.set_int(self.background.transfer, 0);
        self.gl.draw_fullscreen();
        let plan = blur_plan(frost);
        match plan.levels {
            0 => {}
            1 => {
                self.pass(&self.down, &b.quarter.tex, &b.eighth, 1.0, 1.0);
                self.pass(&self.up, &b.eighth.tex, &b.quarter, UP_STEP, plan.weight);
            }
            _ => {
                self.pass(&self.down, &b.quarter.tex, &b.eighth, 1.0, 1.0);
                self.pass(&self.down, &b.eighth.tex, &b.sixteenth, 1.0, 1.0);
                self.pass(&self.up, &b.sixteenth.tex, &b.eighth, UP_STEP, plan.weight);
                self.pass(&self.up, &b.eighth.tex, &b.quarter, UP_STEP, 1.0);
            }
        }
        self.blur = Some(Blur { frost, ..b });
        Ok(())
    }

    fn layer(&mut self, i: usize, layer: &Layer, fb: (u32, u32), transfer: i32, frost: f32) {
        let fade = layer.fade.unwrap_or((0.0, 0.0));
        while self.shape_meshes.len() <= i {
            self.shape_meshes
                .push(Mesh::new(&self.gl, &SHAPE_ATTRIBUTES));
            self.glyph_meshes
                .push(Mesh::new(&self.gl, &GLYPH_ATTRIBUTES));
        }
        if !layer.shapes.is_empty() {
            shape_vertices(&layer.shapes, &mut self.scratch);
            self.shape_meshes[i].upload(&self.scratch);
            if let Some(b) = &self.blur {
                b.quarter.tex.bind();
            }
            let p = &self.shape;
            p.program.bind();
            p.program.set_vec2(p.view, VIEW_W, VIEW_H);
            p.program.set_vec2(p.fb, fb.0 as f32, fb.1 as f32);
            p.program.set_int(p.transfer, transfer);
            p.program.set_float(p.alpha, layer.alpha);
            p.program.set_vec2(p.fade, fade.0, fade.1);
            p.program.set_float(p.frost, frost);
            self.shape_meshes[i].draw();
        }
        if !layer.glyphs.is_empty() {
            glyph_vertices(
                &layer.glyphs,
                (self.atlas.width, self.atlas.height),
                &mut self.scratch,
            );
            self.glyph_meshes[i].upload(&self.scratch);
            self.atlas.bind();
            let p = &self.text;
            p.program.bind();
            p.program.set_vec2(p.view, VIEW_W, VIEW_H);
            p.program.set_int(p.transfer, transfer);
            p.program.set_float(p.alpha, layer.alpha);
            p.program.set_vec2(p.fade, fade.0, fade.1);
            self.glyph_meshes[i].draw();
        }
    }

    /// The scene into the target bound by `bind` (`fb` its size in pixels).
    fn draw(&mut self, target: &Framebuffer, scene: &Scene) -> Result<(), String> {
        self.ensure_blur(scene.frost)?;
        let transfer = match scene.transfer {
            Transfer::Sdr => 0,
            Transfer::Pq => 1,
            Transfer::Hlg => 2,
        };
        let fb = (target.width, target.height);
        match scene.backdrop {
            Backdrop::Background => {
                target.bind_invalidated();
                self.background.program.bind();
                self.background
                    .program
                    .set_int(self.background.transfer, transfer);
                self.gl.draw_fullscreen();
            }
            Backdrop::Clear => {
                target.bind();
                self.gl.clear(CLEAR);
            }
        }
        self.gl.blend(true);
        for (i, layer) in scene.layers.iter().enumerate() {
            if !layer.is_empty() && layer.alpha > 0.0 {
                self.layer(i, layer, fb, transfer, scene.frost);
            }
        }
        self.gl.blend(false);
        Ok(())
    }

    fn query(&mut self) -> Option<Query> {
        if let Some(q) = self.free_queries.pop() {
            return Some(q);
        }
        if self.pending.len() >= QUERIES {
            return None;
        }
        Query::new(&self.gl)
    }

    /// The scene drawn into a texture of its own and read back: RGBA8, rows top first. For
    /// the build machine's screenshot.
    pub fn offscreen(&mut self, scene: &Scene, size: (u32, u32)) -> Result<Vec<u8>, String> {
        let target = Target::new(&self.gl, size, TexFormat::Rgba8)?;
        self.draw(&target.fbo, scene)?;
        target.fbo.bind();
        let read = Readback::load(self.display.egl(), &self.gl)?;
        let px = read.rgba(size.0, size.1)?;
        match self.gl.take_error() {
            None => Ok(px),
            Some(e) => Err(format!("GL error {e:#06x} drawing the frame")),
        }
    }
}

impl Painter for Renderer {
    fn can_draw(&self) -> bool {
        true
    }

    fn import_set(&mut self, set: BufferSet) -> Result<(), String> {
        self.slots.clear();
        for b in &set.buffers {
            let i = b.info;
            let plane = DmaPlane {
                fd: b.fd.as_fd(),
                offset: i.offset,
                pitch: i.pitch,
            };
            let image = self.display.import_dmabuf_planes(
                (i.width, i.height),
                i.format.fourcc(),
                &[plane],
                Some(i.modifier.value()),
                None,
            )?;
            let image = Rc::new(image);
            let rb = Renderbuffer::from_image(&self.gl, &image)?;
            let fbo = Framebuffer::of_renderbuffer(&self.gl, &rb, (i.width, i.height))?;
            self.slots.push(Slot {
                id: i.id,
                fbo,
                _rb: rb,
            });
        }
        // the descriptors close here: each import holds its buffer
        drop(set);
        Ok(())
    }

    fn drop_set(&mut self) {
        self.slots.clear();
    }

    fn render(&mut self, buffer: BufferId, scene: &Scene) -> Result<Rendered, String> {
        let t0 = Instant::now();
        self.gl.take_error();
        let Some(index) = self.slots.iter().position(|s| s.id == buffer) else {
            return Err("the buffer isn't imported".to_string());
        };
        let query = self.query();
        if let Some(q) = &query {
            q.begin();
        }
        // the slot is taken out while it is drawn into, and put back
        let slot = self.slots.swap_remove(index);
        let drawn = self.draw(&slot.fbo, scene);
        self.slots.push(slot);
        if let Some(q) = query {
            q.end();
            self.pending.push_back(q);
        }
        drawn?;
        let fence = self.display.fence(&self.gl)?;
        Ok(Rendered {
            fence: Some(fence),
            cpu_ms: t0.elapsed().as_secs_f64() * 1000.0,
            gl_error: self.gl.take_error(),
        })
    }

    fn gpu_times(&mut self) -> Vec<f64> {
        let mut out = Vec::new();
        while let Some(ns) = self.pending.front().and_then(|q| q.result_ns()) {
            if let Some(q) = self.pending.pop_front() {
                out.push(ns as f64 / 1e6);
                self.free_queries.push(q);
            }
        }
        // the GPU's timer was disturbed (EXT_disjoint_timer_query): not to be trusted
        if self.gl.timer_disjoint() {
            out.clear();
        }
        out
    }
}
