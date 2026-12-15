// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The GL renderer, the only GL user besides the bindings: EGL surfaceless (Mesa's render
//! node, V3D's on the Pi 5; the core owns the display, so Home opens no DRM node), a GLES 3
//! context current on the `ui` thread, the lent buffers imported once each as render targets,
//! and a frame:
//!
//! 1. once, and again only when the frost or what lies over the background changes (a key
//!    in Settings; the hero's backdrop coming in or cross-fading): the background (Home's
//!    generated one, then the pictures over it, `Scene::background`) drawn at a quarter of
//!    the frame's size and blurred as the frost
//!    says (`crate::frost::BlurPlan`: the dual filter, the spike's down passes and Home's own
//!    up pass, down to 1/16 and back up to 1/4 at most, fewer passes for less frost, never
//!    more): what glass with only the background beneath samples (level 0). The background
//!    never moves, so this is ADR-0012's "glass over a still backdrop" (4.5 ms measured),
//!    never a blur a frame. Glass over playing video plugs in here: the tapped picture drawn
//!    into the quarter-size target in place of the background, as the probe does
//!    (`ui/probe/src/gles.rs`), and blurred at each new picture; v1 draws its glass over video
//!    as the design's still fallback instead.
//! 2. the captures the frame's glass needs (`crate::levels`: glass over other glass, words or
//!    tiles samples what is beneath it), each only if what it holds changed: the draws beneath
//!    drawn again into a target of their own, scissored to the capture's region, at half the
//!    frame's size (filtered down to a quarter) for little frost or straight at a quarter for
//!    more, then blurred there as the background is, through the same passes, scissored. All
//!    before the frame: its own render pass is never broken to read what it drew.
//! 3. into the lent buffer: the background and the pictures over it (or transparent while a
//!    file plays), then the draws in order, each layer's shapes and its glyphs, blended
//!    premultiplied, the glass of each level sampling its texture, a picture its own.
//!
//! The library's pictures are textures of their own (`crate::pictures` decides which, and
//! when: at most two uploaded a frame, the rest let go past their budget), uploaded from the
//! core's premultiplied RGBA as they are and sampled with plain linear filtering: each is
//! asked at the size it is drawn at.
//!
//! Each frame is timed on the GPU (a timer query, read when it is ready, never waited for)
//! and ends with a native fence for the core.

use std::collections::{HashMap, VecDeque};
use std::os::fd::AsFd;
use std::rc::Rc;
use std::time::Instant;

use tern_api::library::Image;
use tern_api::plane::Transfer;
use tern_api::plane::gpu::{BufferId, BufferSet};

use crate::frost::blur_plan;
use crate::glass;
use crate::levels::{self, Draw, Fresh, Kept, MAX_CAPTURES, Plan, Rect, SHARP_FROST, What};
use crate::paint::{Painter, Rendered};
use crate::scene::{
    Backdrop, GLYPH_ATTRIBUTES, SHAPE_ATTRIBUTES, Scene, Shape, VIEW_H, VIEW_W, glyph_vertices,
    shape_vertices,
};
use crate::shaders;
use crate::sys::egl::{Context, Display, DmaPlane, Egl};
use crate::sys::gl::{
    self, Framebuffer, Gl, Mesh, Program, Query, Renderbuffer, Sampler, TexFormat, Texture, Uniform,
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

/// The levels of detail of what the glass samples (`crate::lens::LOD_MAX` below its own).
const LEVELS: u32 = crate::lens::LOD_MAX as u32 + 1;

impl Target {
    fn new(gl: &Rc<Gl>, size: (u32, u32), format: TexFormat) -> Result<Target, String> {
        Target::with_levels(gl, size, format, 1)
    }

    /// With `levels` levels of detail, drawn into at level 0.
    fn with_levels(
        gl: &Rc<Gl>,
        size: (u32, u32),
        format: TexFormat,
        levels: u32,
    ) -> Result<Target, String> {
        let tex = Texture::with_levels(gl, size, format, levels)?;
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
    /// What lay over the background (`levels::background_signature`).
    over: u64,
}

impl Blur {
    fn new(gl: &Rc<Gl>) -> Result<Blur, String> {
        let make = |format: TexFormat| -> Result<Blur, String> {
            let (w, h) = (VIEW_W as u32, VIEW_H as u32);
            let size = |d: u32| (w.div_ceil(d), h.div_ceil(d));
            Ok(Blur {
                quarter: Target::with_levels(gl, size(4), format, LEVELS)?,
                eighth: Target::new(gl, size(8), format)?,
                sixteenth: Target::new(gl, size(16), format)?,
                format,
                frost: f32::NAN,
                over: 0,
            })
        };
        // 16-bit float keeps the dark gradients from banding; 8-bit where it can't be drawn
        make(TexFormat::Rgba16f).or_else(|_| make(TexFormat::Rgba8))
    }
}

/// A capture's target (`crate::levels`): what the glass of its level samples, at a quarter of
/// the frame's size, and what it holds.
struct Level {
    target: Target,
    kept: Option<Kept>,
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
    /// What the glass reads its texture with: through its levels of detail (the rim's soft
    /// taps); none where the levels can't be made (the rim then reads level 0).
    trilinear: Option<Sampler>,
    atlas: Texture,
    /// Per draw call of the frame (`levels::Plan::draws`), by its index.
    shape_meshes: Vec<Mesh>,
    /// Per picture over the background.
    back_meshes: Vec<Mesh>,
    /// The library's pictures, by the store's numbers (`crate::pictures`).
    pictures: HashMap<u32, Texture>,
    glyph_meshes: Vec<Mesh>,
    scratch: Vec<f32>,
    blur: Option<Blur>,
    /// Where a capture is drawn at half the frame's size before it is filtered down.
    half: Option<Target>,
    /// The captures' targets, made at the start: as many captures as there are.
    levels: Vec<Level>,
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
        let shape = build(
            "shape",
            shaders::SHAPE_VS,
            &shaders::shape_fs(),
            &["u_blur", "u_pic"],
        )?;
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
            trilinear: Some(Sampler::trilinear(&gl)),
            atlas,
            shape_meshes: Vec::new(),
            back_meshes: Vec::new(),
            pictures: HashMap::new(),
            glyph_meshes: Vec::new(),
            scratch: Vec::new(),
            blur: None,
            half: None,
            levels: Vec::new(),
            slots: Vec::new(),
            free_queries: Vec::new(),
            pending: VecDeque::new(),
            display,
            gl,
        };
        // the setting's default; the first frame makes it again if the frost differs
        r.gl.take_error();
        let first = Scene::new(
            Backdrop::Background,
            Vec::new(),
            Transfer::Sdr,
            f32::from(crate::frost::DEFAULT_PERCENT) / 100.0,
        );
        r.ensure_blur(&first)?;
        if let Some(e) = r.gl.take_error() {
            // the levels of detail couldn't be made (a format the driver can't make them
            // for): the glass reads level 0 alone
            r.trilinear = None;
            lines.push(format!(
                "the glass's levels of detail: GL error {e:#06x}; its rim reads level 0"
            ));
        }
        lines.push(format!(
            "the background blurred into {} targets (again only when the frost changes)",
            r.blur.as_ref().map_or("no", |b| b.format.name())
        ));
        lines.push(match r.make_levels() {
            Ok(()) => format!(
                "glass over glass: up to {} captures, each made again only when what is \
                 beneath it changes",
                r.levels.len()
            ),
            Err(e) => format!(
                "glass over glass: {} captures of {MAX_CAPTURES} ({e}); glass above them \
                 samples the background's blur",
                r.levels.len()
            ),
        });
        Ok((r, lines))
    }

    /// The captures' targets: one at half the frame's size to draw in, and one at a quarter
    /// for each capture. Those made stay if one fails.
    fn make_levels(&mut self) -> Result<(), String> {
        let format = self.blur.as_ref().map_or(TexFormat::Rgba8, |b| b.format);
        let (w, h) = (VIEW_W as u32, VIEW_H as u32);
        self.half = Some(Target::new(&self.gl, (w / 2, h / 2), TexFormat::Rgba8)?);
        while self.levels.len() < MAX_CAPTURES {
            let target =
                Target::with_levels(&self.gl, (w.div_ceil(4), h.div_ceil(4)), format, LEVELS)?;
            self.levels.push(Level { target, kept: None });
        }
        Ok(())
    }

    /// `src` filtered into `dst` (only over `region` when one is given), the taps `step`
    /// source texels apart. With a `weight` under 1 (an up pass), blended over what `dst` held
    /// by that much.
    fn pass(
        &self,
        prog: &Prog,
        src: &Texture,
        dst: &Target,
        step: f32,
        weight: f32,
        region: Option<&Rect>,
    ) {
        dst.fbo.bind();
        self.gl
            .scissor(region.map(|r| r.pixels((dst.tex.width, dst.tex.height))));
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

    /// The blur for `frost` made in `quarter` (holding a picture at a quarter of the frame's
    /// size), through `eighth` and `sixteenth`; only over `region` when one is given.
    fn blur_in(
        &self,
        quarter: &Target,
        eighth: &Target,
        sixteenth: &Target,
        frost: f32,
        region: Option<&Rect>,
    ) {
        let plan = blur_plan(frost);
        match plan.levels {
            0 => {}
            1 => {
                self.pass(&self.down, &quarter.tex, eighth, 1.0, 1.0, region);
                self.pass(&self.up, &eighth.tex, quarter, UP_STEP, plan.weight, region);
            }
            _ => {
                self.pass(&self.down, &quarter.tex, eighth, 1.0, 1.0, region);
                self.pass(&self.down, &eighth.tex, sixteenth, 1.0, 1.0, region);
                self.pass(
                    &self.up,
                    &sixteenth.tex,
                    eighth,
                    UP_STEP,
                    plan.weight,
                    region,
                );
                self.pass(&self.up, &eighth.tex, quarter, UP_STEP, 1.0, region);
            }
        }
    }

    /// The blurred background for the scene's frost and what lies over its background,
    /// made again only when either changed (and with it every capture).
    fn ensure_blur(&mut self, scene: &Scene) -> Result<(), String> {
        let frost = scene.frost;
        let over = levels::background_signature(scene);
        if self
            .blur
            .as_ref()
            .is_some_and(|b| b.frost == frost && b.over == over)
        {
            return Ok(());
        }
        let b = match self.blur.take() {
            Some(b) => b,
            None => Blur::new(&self.gl)?,
        };
        b.quarter.fbo.bind_invalidated();
        // the blur keeps sRGB values: the glass puts them through the output's curve
        let size = (b.quarter.tex.width, b.quarter.tex.height);
        self.background_pass(scene, size, 0);
        self.blur_in(&b.quarter, &b.eighth, &b.sixteenth, frost, None);
        b.quarter.tex.make_mipmaps();
        self.blur = Some(Blur { frost, over, ..b });
        for l in &mut self.levels {
            l.kept = None;
        }
        Ok(())
    }

    /// Home's background into the bound target (`fb` its size), then the pictures over it,
    /// through the curve `transfer` says (0: sRGB as it is, what the blur keeps).
    fn background_pass(&self, scene: &Scene, fb: (u32, u32), transfer: i32) {
        self.background.program.bind();
        self.background
            .program
            .set_int(self.background.transfer, transfer);
        self.gl.draw_fullscreen();
        if scene.background.is_empty() {
            return;
        }
        self.gl.blend(true);
        for (s, mesh) in scene.background.iter().zip(&self.back_meshes) {
            let Some(t) = s.pic.and_then(|p| self.pictures.get(&p.tex)) else {
                continue;
            };
            t.bind();
            self.shape_uniforms(fb, transfer, 1.0, (0.0, 0.0), scene.frost);
            mesh.draw();
        }
        self.gl.blend(false);
    }

    /// The shape program bound with a draw's uniforms.
    fn shape_uniforms(
        &self,
        fb: (u32, u32),
        transfer: i32,
        alpha: f32,
        fade: (f32, f32),
        frost: f32,
    ) {
        let p = &self.shape;
        p.program.bind();
        p.program.set_vec2(p.view, VIEW_W, VIEW_H);
        p.program.set_vec2(p.fb, fb.0 as f32, fb.1 as f32);
        p.program.set_int(p.transfer, transfer);
        p.program.set_float(p.alpha, alpha);
        p.program.set_vec2(p.fade, fade.0, fade.1);
        p.program.set_float(p.frost, frost);
    }

    /// Each draw call's vertices into its meshes, and each picture's over the background.
    fn upload(&mut self, scene: &Scene, plan: &Plan) {
        while self.back_meshes.len() < scene.background.len() {
            self.back_meshes
                .push(Mesh::new(&self.gl, &SHAPE_ATTRIBUTES));
        }
        for (s, mesh) in scene.background.iter().zip(self.back_meshes.iter_mut()) {
            shape_vertices(std::slice::from_ref::<Shape>(s), &mut self.scratch);
            mesh.upload(&self.scratch);
        }
        while self.shape_meshes.len() < plan.draws.len() {
            self.shape_meshes
                .push(Mesh::new(&self.gl, &SHAPE_ATTRIBUTES));
            self.glyph_meshes
                .push(Mesh::new(&self.gl, &GLYPH_ATTRIBUTES));
        }
        for (d, draw) in plan.draws.iter().enumerate() {
            let layer = &scene.layers[draw.layer];
            match draw.what {
                What::Shapes { start, end } => {
                    shape_vertices(&layer.shapes[start..end], &mut self.scratch);
                    self.shape_meshes[d].upload(&self.scratch);
                }
                What::Glyphs => {
                    glyph_vertices(
                        &layer.glyphs,
                        (self.atlas.width, self.atlas.height),
                        &mut self.scratch,
                    );
                    self.glyph_meshes[d].upload(&self.scratch);
                }
            }
        }
    }

    /// Draw call `d` into the bound target (`fb` its size in pixels).
    fn draw_one(&self, d: usize, draw: &Draw, scene: &Scene, fb: (u32, u32), transfer: i32) {
        let layer = &scene.layers[draw.layer];
        let fade = layer.fade.unwrap_or((0.0, 0.0));
        match draw.what {
            What::Shapes { .. } if draw.tex != 0 => {
                // a picture: its own texture where the glass's would be, read plainly
                let Some(t) = self.pictures.get(&draw.tex) else {
                    return;
                };
                t.bind();
                self.shape_uniforms(fb, transfer, layer.alpha, fade, scene.frost);
                if let Some(m) = self.shape_meshes.get(d) {
                    m.draw();
                }
            }
            What::Shapes { .. } => {
                let beneath = match draw.level {
                    0 => self.blur.as_ref().map(|b| &b.quarter.tex),
                    k => self.levels.get(k - 1).map(|l| &l.target.tex),
                };
                if let Some(t) = beneath {
                    t.bind();
                }
                self.shape_uniforms(fb, transfer, layer.alpha, fade, scene.frost);
                if let Some(m) = self.shape_meshes.get(d) {
                    if let Some(s) = &self.trilinear {
                        s.bind(true);
                    }
                    m.draw();
                    if let Some(s) = &self.trilinear {
                        s.bind(false);
                    }
                }
            }
            What::Glyphs => {
                self.atlas.bind();
                let p = &self.text;
                p.program.bind();
                p.program.set_vec2(p.view, VIEW_W, VIEW_H);
                p.program.set_int(p.transfer, transfer);
                p.program.set_float(p.alpha, layer.alpha);
                p.program.set_vec2(p.fade, fade.0, fade.1);
                if let Some(m) = self.glyph_meshes.get(d) {
                    m.draw();
                }
            }
        }
    }

    /// Capture `k` of `plan` made over `region`: the draws beneath it drawn again (in sRGB,
    /// as the background's blur is kept), filtered and blurred as the frost says, into its
    /// level's target.
    fn capture(&self, k: usize, plan: &Plan, scene: &Scene, region: &Rect) {
        let (Some(b), Some(half), Some(level), Some(c)) = (
            self.blur.as_ref(),
            self.half.as_ref(),
            self.levels.get(k),
            plan.captures.get(k),
        ) else {
            return;
        };
        let sharp = scene.frost <= SHARP_FROST;
        let base = if sharp { half } else { &level.target };
        let size = (base.tex.width, base.tex.height);
        base.fbo.bind_invalidated();
        self.gl.scissor(Some(region.pixels(size)));
        self.background_pass(scene, size, 0);
        self.gl.blend(true);
        for (d, draw) in plan.draws.iter().enumerate().take(c.draws) {
            self.draw_one(d, draw, scene, size, 0);
        }
        self.gl.blend(false);
        if sharp {
            self.pass(&self.down, &half.tex, &level.target, 1.0, 1.0, Some(region));
        }
        self.blur_in(
            &level.target,
            &b.eighth,
            &b.sixteenth,
            scene.frost,
            Some(region),
        );
        self.gl.scissor(None);
        level.target.tex.make_mipmaps();
    }

    /// The scene into the target bound by `bind` (`fb` its size in pixels).
    fn draw(&mut self, target: &Framebuffer, scene: &Scene) -> Result<(), String> {
        let mut plan = levels::plan(scene);
        plan.truncate(self.levels.len());
        self.upload(scene, &plan);
        self.ensure_blur(scene)?;
        let mut sigs: Vec<u64> = Vec::with_capacity(plan.captures.len());
        for k in 0..plan.captures.len() {
            match levels::fresh(self.levels[k].kept, scene, &plan, k, &sigs) {
                Fresh::Keep(sig) => sigs.push(sig),
                Fresh::Capture(c) => {
                    self.capture(k, &plan, scene, &c.region);
                    self.levels[k].kept = Some(c);
                    sigs.push(c.sig);
                }
            }
        }
        let transfer = match scene.transfer {
            Transfer::Sdr => 0,
            Transfer::Pq => 1,
            Transfer::Hlg => 2,
        };
        let fb = (target.width, target.height);
        match scene.backdrop {
            Backdrop::Background => {
                target.bind_invalidated();
                self.background_pass(scene, fb, transfer);
            }
            Backdrop::Clear => {
                target.bind();
                self.gl.clear(CLEAR);
            }
        }
        self.gl.blend(true);
        for (d, draw) in plan.draws.iter().enumerate() {
            self.draw_one(d, draw, scene, fb, transfer);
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

    fn upload(&mut self, tex: u32, image: &Image) -> Result<(), String> {
        self.gl.take_error();
        let t = Texture::with_pixels(&self.gl, (image.width, image.height), &image.rgba)?;
        self.pictures.insert(tex, t);
        Ok(())
    }

    fn free(&mut self, tex: u32) {
        // the texture is deleted as it is dropped, here on the GL thread
        self.pictures.remove(&tex);
    }
}
