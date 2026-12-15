// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The GL painter: EGL surfaceless (Mesa's first render node, V3D's on the Pi 5; the core
//! owns the display, so the probe opens no DRM node of its own), a GLES 3 context current on
//! the `ui` thread, the lent buffers imported once each as render targets, and the frame:
//!
//! 1. the backdrop into a 1/4-size copy (480x270): the tapped picture through the external
//!    sampler (`shaders::TAP_FS`), or a still pattern drawn once;
//! 2. the spike's chain from a 1/4-size copy (`blur::from_quarter`: down to 1/8, up to 1/4),
//!    in rgba8 or rgba16f;
//! 3. into the lent buffer: cleared transparent (the video shows through), an optional slow
//!    pass, then four glass panels reading the blur (`glass::GLASS_FS`).
//!
//! Each frame is timed on the GPU (a timer query, read when it is ready, never waited for)
//! and on the CPU, and ends with a native fence (or only a flush: the probe's frame with no
//! fence). Every GL call of the program is in this file and the binding modules.

use std::collections::VecDeque;
use std::os::fd::AsFd;
use std::rc::Rc;
use std::time::Instant;

use tern_api::plane::gpu::{BufferId, BufferSet};
use tern_api::plane::tap::TapFrame;
use tern_api::playback::status::{ColourRange, ColourTags, Matrix};

use crate::blur::{self, Buf, Filter};
use crate::glass;
use crate::paint::{Backdrop, Job, Painter, Precision, Rendered, TapImport};
use crate::report::fourcc_text;
use crate::scene;
use crate::shaders;
use crate::sys::egl::{Context, Display, DmaPlane, Egl, YuvHints, YuvMatrix};
use crate::sys::gl::{
    self, Framebuffer, Gl, Mesh, Program, Query, Renderbuffer, TexFormat, Texture, Uniform,
};

/// The glass panels over the video.
const PANELS: usize = 4;
/// The still backdrop: the spike's moving pattern, stopped at this time.
const STILL_AT: f32 = 3.0;
/// Opaque black, for the backdrop's own targets.
const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
/// Transparent: where the UI's frame has no glass, the video shows.
const CLEAR: [f32; 4] = [0.0; 4];
/// Timer queries kept for frames whose time hasn't come back yet.
const QUERIES: usize = 16;

/// The extensions the probe's path needs, reported once.
const GL_WANTED: &[&str] = &[
    "GL_OES_EGL_image",
    "GL_OES_EGL_image_external",
    "GL_OES_EGL_image_external_essl3",
    "GL_EXT_color_buffer_half_float",
    "GL_EXT_disjoint_timer_query",
];
const EGL_WANTED: &[&str] = &[
    "EGL_EXT_image_dma_buf_import",
    "EGL_EXT_image_dma_buf_import_modifiers",
    "EGL_ANDROID_native_fence_sync",
];
/// The tap's formats on the box: 10-bit and 8-bit HEVC from the Pi's decoder.
const TAP_FORMATS: [&[u8; 4]; 2] = [b"P030", b"NV12"];

/// A program and the uniforms the probe sets.
struct Prog {
    program: Program,
    view: Uniform,
    time: Uniform,
    step: Uniform,
    origin: Uniform,
    extent: Uniform,
    iterations: Uniform,
}

impl Prog {
    fn build(gl: &Rc<Gl>, vs: &str, fs: &str, sampler: &str) -> Result<Prog, String> {
        let samplers: &[&str] = if sampler.is_empty() { &[] } else { &[sampler] };
        let program = Program::build(gl, vs, fs, samplers)?;
        Ok(Prog {
            view: program.uniform("u_view"),
            time: program.uniform("u_time"),
            step: program.uniform("u_step"),
            origin: program.uniform("u_origin"),
            extent: program.uniform("u_extent"),
            iterations: program.uniform("u_iterations"),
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

/// The glass's own targets in one precision: the 1/4-size copy, 1/8, and back up to 1/4.
struct Blur {
    quarter: Target,
    eighth: Target,
    up: Target,
    /// What they hold.
    content: Option<Backdrop>,
}

impl Blur {
    fn new(gl: &Rc<Gl>, precision: Precision) -> Result<Blur, String> {
        let format = match precision {
            Precision::Rgba8 => TexFormat::Rgba8,
            Precision::Rgba16f => TexFormat::Rgba16f,
        };
        let sizes = scene::pyramid(scene::WIDTH, scene::HEIGHT, 3);
        let (Some(&quarter), Some(&eighth)) = (sizes.get(1), sizes.get(2)) else {
            return Err("no pyramid".to_string());
        };
        Ok(Blur {
            quarter: Target::new(gl, quarter, format)?,
            eighth: Target::new(gl, eighth, format)?,
            up: Target::new(gl, quarter, format)?,
            content: None,
        })
    }

    /// The chain's target for a level (`blur::from_quarter`'s).
    fn target(&self, b: Buf) -> Option<&Target> {
        match b {
            Buf::Down(2) => Some(&self.quarter),
            Buf::Down(3) => Some(&self.eighth),
            Buf::Up(2) => Some(&self.up),
            Buf::Backdrop | Buf::Down(_) | Buf::Up(_) => None,
        }
    }
}

/// A lent buffer, imported: the render target over its dma-buf.
struct Slot {
    id: BufferId,
    fbo: Framebuffer,
    _rb: Renderbuffer,
}

/// The tapped picture, imported, and where its visible part is.
struct Tap {
    tex: Texture,
    origin: (f32, f32),
    extent: (f32, f32),
    step: (f32, f32),
}

pub struct Gles {
    display: Rc<Display>,
    gl: Rc<Gl>,
    glass: Prog,
    down: Prog,
    up: Prog,
    copy: Prog,
    pattern: Prog,
    heavy: Prog,
    /// None when its shader didn't build (no external sampler): the tap isn't drawn.
    tap_prog: Option<Prog>,
    panels: Mesh,
    scratch: Vec<f32>,
    slots: Vec<Slot>,
    blurs: Vec<(Precision, Blur)>,
    tap: Option<Tap>,
    free_queries: Vec<Query>,
    pending: VecDeque<(u64, Query)>,
}

impl Gles {
    /// The GL stack on this thread, and the lines saying what it is. Fails without Mesa (the
    /// build machine's tests, an image without it) or without what the path needs.
    pub fn new() -> Result<(Gles, Vec<String>), String> {
        let egl = Egl::load()?;
        let display = Display::surfaceless(&egl)?;
        let ctx: Rc<Context> = Context::create_current(&display)?;
        let gl = Gl::load(&ctx)?;
        let mut lines = Vec::new();
        let have = |list: &[&str], has: &dyn Fn(&str) -> bool| {
            let (present, absent): (Vec<&str>, Vec<&str>) = list.iter().partition(|e| has(e));
            format!(
                "present: {}; absent: {}",
                present.join(" "),
                if absent.is_empty() {
                    "none".to_string()
                } else {
                    absent.join(" ")
                }
            )
        };
        lines.push(format!(
            "gl: EGL {}.{} surfaceless, {}, renderer {}; EGL {}; GL {}",
            display.version.0,
            display.version.1,
            gl.string(gl::VERSION),
            gl.string(gl::RENDERER),
            have(EGL_WANTED, &|e| display.has(e)),
            have(GL_WANTED, &|e| gl.has(e)),
        ));
        for f in TAP_FORMATS {
            let fourcc = u32::from_le_bytes(*f);
            let text = match display.dmabuf_modifiers(fourcc) {
                Ok(m) if m.is_empty() => "none".to_string(),
                Ok(m) => m
                    .iter()
                    .map(|(m, ext)| {
                        format!("{m:#018x}{}", if *ext { " (external only)" } else { "" })
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
                Err(e) => format!("unknown ({e})"),
            };
            lines.push(format!(
                "modifiers EGL imports {} with: {text}",
                fourcc_text(fourcc)
            ));
        }
        let build = |name: &str, vs: &str, fs: &str, sampler: &str| {
            Prog::build(&gl, vs, fs, sampler).map_err(|e| format!("{name} shader: {e}"))
        };
        let tap_prog = match build("tap", glass::FULL_VS, shaders::TAP_FS, "u_src") {
            Ok(p) => Some(p),
            Err(e) => {
                lines.push(format!("FAILED {e}: the tap is not drawn"));
                None
            }
        };
        let g = Gles {
            glass: build("glass", glass::QUAD_VS, glass::GLASS_FS, "u_blur")?,
            down: build("down", glass::FULL_VS, glass::DOWN_FS, "u_src")?,
            up: build("up", glass::FULL_VS, glass::UP_FS, "u_src")?,
            copy: build("copy", glass::FULL_VS, glass::COPY_FS, "u_src")?,
            pattern: build("pattern", glass::FULL_VS, glass::PATTERN_FS, "")?,
            heavy: build("heavy", glass::FULL_VS, shaders::HEAVY_FS, "")?,
            tap_prog,
            panels: Mesh::new(&gl, &scene::ATTRIBUTES),
            scratch: Vec::new(),
            slots: Vec::new(),
            blurs: Vec::new(),
            tap: None,
            free_queries: Vec::new(),
            pending: VecDeque::new(),
            display,
            gl,
        };
        Ok((g, lines))
    }

    /// The blur targets of a precision, made at their first use.
    fn blur_index(&mut self, p: Precision) -> Result<usize, String> {
        if let Some(i) = self.blurs.iter().position(|(q, _)| *q == p) {
            return Ok(i);
        }
        let b = Blur::new(&self.gl, p)?;
        self.blurs.push((p, b));
        Ok(self.blurs.len() - 1)
    }

    /// `src` filtered into all of `dst`, the taps `step` source texels apart.
    fn pass(&self, prog: &Prog, src: &Texture, dst: &Target, step: f32) {
        dst.fbo.bind();
        self.gl.clear(BLACK);
        prog.program.bind();
        prog.program.set_vec2(
            prog.step,
            step / src.width.max(1) as f32,
            step / src.height.max(1) as f32,
        );
        src.bind();
        self.gl.draw_fullscreen();
    }

    /// The chain's passes after its first (the backdrop into the 1/4-size copy, done by the
    /// caller).
    fn blur_rest(&self, b: &Blur) {
        for p in blur::from_quarter().passes.iter().skip(1) {
            let (Some(src), Some(dst)) = (b.target(p.from), b.target(p.to)) else {
                continue;
            };
            let prog = match p.filter {
                Filter::Copy => &self.copy,
                Filter::Down => &self.down,
                Filter::Up => &self.up,
            };
            self.pass(prog, &src.tex, dst, p.step);
        }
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
}

/// The matrix and range the tapped picture is converted with: the video plane's.
fn yuv_hints(tags: &ColourTags) -> Option<YuvHints> {
    let matrix = match tags.matrix {
        Matrix::Bt709 => YuvMatrix::Rec709,
        Matrix::Bt2020Ncl | Matrix::Bt2020Cl => YuvMatrix::Rec2020,
        Matrix::Bt470Bg | Matrix::Smpte170M => YuvMatrix::Rec601,
        Matrix::Rgb
        | Matrix::Unspecified
        | Matrix::Fcc
        | Matrix::Smpte240M
        | Matrix::YCgCo
        | Matrix::Smpte2085
        | Matrix::ChromaDerivedNcl
        | Matrix::ChromaDerivedCl
        | Matrix::ICtCp
        | Matrix::Other(_) => return None,
    };
    let full_range = match tags.range {
        ColourRange::Full => true,
        ColourRange::Limited | ColourRange::Unspecified => false,
    };
    Some(YuvHints { matrix, full_range })
}

impl Painter for Gles {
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

    fn import_tap(&mut self, frame: TapFrame, first: bool) -> TapImport {
        let t0 = Instant::now();
        self.tap = None;
        let planes: Option<Vec<DmaPlane<'_>>> = frame
            .planes
            .iter()
            .map(|p| {
                let o = frame.objects.get(usize::try_from(p.object).ok()?)?;
                Some(DmaPlane {
                    fd: o.fd.as_fd(),
                    offset: p.offset,
                    pitch: p.pitch,
                })
            })
            .collect();
        let size = (frame.width, frame.height);
        let image = match planes {
            Some(planes) => self
                .display
                .import_dmabuf_planes(
                    size,
                    frame.fourcc,
                    &planes,
                    Some(frame.modifier),
                    yuv_hints(&frame.colour.tags),
                )
                .map(Rc::new),
            None => Err("a plane names no object of the picture".to_string()),
        };
        let (image_result, external, texture_2d) = match &image {
            Ok(img) => {
                let texture_2d = first.then(|| Texture::from_image(&self.gl, img, size).map(drop));
                match Texture::external_from_image(&self.gl, img, size) {
                    Ok(tex) => {
                        let (w, h) = (frame.width.max(1) as f32, frame.height.max(1) as f32);
                        let c = frame.crop;
                        // the taps reach one 1080p pixel's worth of source texels
                        let k = (c.width as f32 / scene::WIDTH as f32).max(1.0);
                        self.tap = Some(Tap {
                            tex,
                            origin: (c.left as f32 / w, c.top as f32 / h),
                            extent: (c.width as f32 / w, c.height as f32 / h),
                            step: (k / w, k / h),
                        });
                        (Ok(()), Ok(()), texture_2d)
                    }
                    Err(e) => (Ok(()), Err(e), texture_2d),
                }
            }
            Err(e) => (Err(e.clone()), Err("no image".to_string()), None),
        };
        // the descriptors close here: the image holds the buffers
        drop(frame);
        TapImport {
            image: image_result,
            external,
            texture_2d,
            cpu_ms: t0.elapsed().as_secs_f64() * 1000.0,
        }
    }

    fn drop_tap(&mut self) {
        self.tap = None;
    }

    fn render(&mut self, buffer: BufferId, job: &Job, tag: u64) -> Result<Rendered, String> {
        let t0 = Instant::now();
        self.gl.take_error();
        let bi = self.blur_index(job.precision)?;
        let query = self.query();
        if let Some(q) = &query {
            q.begin();
        }
        let mut tap_fence = None;
        let tapped = job.tap && job.backdrop == Backdrop::Video;
        if let (true, Some(tap), Some(prog)) = (tapped, &self.tap, &self.tap_prog) {
            let b = &self.blurs[bi].1;
            b.quarter.fbo.bind();
            self.gl.clear(BLACK);
            prog.program.bind();
            prog.program.set_vec2(prog.step, tap.step.0, tap.step.1);
            prog.program
                .set_vec2(prog.origin, tap.origin.0, tap.origin.1);
            prog.program
                .set_vec2(prog.extent, tap.extent.0, tap.extent.1);
            tap.tex.bind();
            self.gl.draw_fullscreen();
            // the picture is read: its fence gives it back
            tap_fence = self.display.fence(&self.gl).ok();
            self.blur_rest(b);
            self.blurs[bi].1.content = Some(Backdrop::Video);
        }
        let content = self.blurs[bi].1.content;
        let still_needed = match job.backdrop {
            Backdrop::Still => content != Some(Backdrop::Still),
            Backdrop::Video => content.is_none(),
        };
        if still_needed {
            let b = &self.blurs[bi].1;
            b.quarter.fbo.bind();
            self.gl.clear(BLACK);
            self.pattern.program.bind();
            self.pattern.program.set_float(self.pattern.time, STILL_AT);
            self.gl.draw_fullscreen();
            self.blur_rest(b);
            self.blurs[bi].1.content = Some(Backdrop::Still);
        }
        let Some(slot) = self.slots.iter().find(|s| s.id == buffer) else {
            if let Some(q) = query {
                q.end();
                self.free_queries.push(q);
            }
            return Err("the buffer isn't imported".to_string());
        };
        slot.fbo.bind();
        self.gl.clear(CLEAR);
        self.gl.blend(true);
        if let Some(n) = job.heavy {
            self.heavy.program.bind();
            self.heavy
                .program
                .set_float(self.heavy.iterations, n as f32);
            self.gl.draw_fullscreen();
        }
        scene::vertices(&scene::panels(PANELS, job.t), &mut self.scratch);
        self.panels.upload(&self.scratch);
        self.blurs[bi].1.up.tex.bind();
        self.glass.program.bind();
        self.glass
            .program
            .set_vec2(self.glass.view, scene::WIDTH as f32, scene::HEIGHT as f32);
        self.panels.draw();
        self.gl.blend(false);
        if let Some(q) = query {
            q.end();
            self.pending.push_back((tag, q));
        }
        let fence = if job.fence {
            Some(self.display.fence(&self.gl)?)
        } else {
            self.gl.flush();
            None
        };
        Ok(Rendered {
            fence,
            tap_fence,
            cpu_ms: t0.elapsed().as_secs_f64() * 1000.0,
            gl_error: self.gl.take_error(),
        })
    }

    fn gpu_times(&mut self) -> Vec<(u64, f64)> {
        let mut out = Vec::new();
        while let Some(ns) = self.pending.front().and_then(|(_, q)| q.result_ns()) {
            if let Some((tag, q)) = self.pending.pop_front() {
                out.push((tag, ns as f64 / 1e6));
                self.free_queries.push(q);
            }
        }
        // the GPU's timer was disturbed (EXT_disjoint_timer_query): these aren't to be trusted
        if self.gl.timer_disjoint() {
            out.clear();
        }
        out
    }
}
