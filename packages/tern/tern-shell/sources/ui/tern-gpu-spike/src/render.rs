// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The renderer: the programs, the two textures, and the passes the runs time (a fill, the
//! UI scene, a moving pattern, the blur pyramid, the glass composite, a copy). Every pass
//! starts with a clear of its target, so V3D doesn't load the target's old contents into
//! its tiles (a tiler stores and loads whole tiles; a clear makes the load unnecessary).
//! Only the last pass of a frame writes the scanout buffer; nothing ever samples it, except
//! the readback step, which measures what that costs.

use std::rc::Rc;
use std::time::Instant;

use crate::scene::{self, Quad};
use crate::shaders;
use crate::sys::gl::{Framebuffer, Gl, Mesh, Program, TexFormat, Texture, Uniform};

/// A program and its uniforms.
pub struct Prog {
    pub program: Program,
    view: Uniform,
    time: Uniform,
    step: Uniform,
}

impl Prog {
    fn build(gl: &Rc<Gl>, vs: &str, fs: &str, sampler: &str) -> Result<Prog, String> {
        let samplers: &[&str] = if sampler.is_empty() { &[] } else { &[sampler] };
        let program = Program::build(gl, vs, fs, samplers)?;
        Ok(Prog {
            view: program.uniform("u_view"),
            time: program.uniform("u_time"),
            step: program.uniform("u_step"),
            program,
        })
    }
}

/// Every program the runs use.
pub struct Programs {
    card: Prog,
    text: Prog,
    glass: Prog,
    background: Prog,
    pattern: Prog,
    down: Prog,
    up: Prog,
    copy: Prog,
}

/// Each program's compile and link time, in ms, by name.
pub type Times = Vec<(&'static str, f64)>;

/// Compiles and links every program; each one's wall time (ms) by name.
pub fn compile_all(gl: &Rc<Gl>) -> Result<(Programs, Times), String> {
    let mut times = Vec::new();
    let mut one = |name: &'static str, vs: &str, fs: &str, sampler: &str| {
        let t = Instant::now();
        let p = Prog::build(gl, vs, fs, sampler).map_err(|e| format!("{name}: {e}"))?;
        times.push((name, t.elapsed().as_secs_f64() * 1000.0));
        Ok::<Prog, String>(p)
    };
    let programs = Programs {
        card: one("card", shaders::QUAD_VS, shaders::CARD_FS, "u_tex")?,
        text: one("text", shaders::QUAD_VS, shaders::TEXT_FS, "u_tex")?,
        glass: one("glass", shaders::QUAD_VS, shaders::GLASS_FS, "u_blur")?,
        background: one("background", shaders::FULL_VS, shaders::BACKGROUND_FS, "")?,
        pattern: one("pattern", shaders::FULL_VS, shaders::PATTERN_FS, "")?,
        down: one("blur down", shaders::FULL_VS, shaders::DOWN_FS, "u_src")?,
        up: one("blur up", shaders::FULL_VS, shaders::UP_FS, "u_src")?,
        copy: one("copy", shaders::FULL_VS, shaders::COPY_FS, "u_src")?,
    };
    Ok((programs, times))
}

/// A texture and the framebuffer drawing into it.
pub struct Target {
    pub tex: Texture,
    pub fbo: Framebuffer,
}

impl Target {
    pub fn new(gl: &Rc<Gl>, size: (u32, u32), format: TexFormat) -> Result<Target, String> {
        let tex = Texture::new(gl, size, format)?;
        let fbo = Framebuffer::of_texture(gl, &tex)
            .map_err(|e| format!("{} {}x{}: {e}", format.name(), size.0, size.1))?;
        Ok(Target { tex, fbo })
    }
}

/// The glass's own targets: the backdrop at 1080p, the pyramid down to 1/8 and back to 1/2.
pub struct Glass {
    pub format: TexFormat,
    backdrop: Target,
    down: Vec<Target>,
    up: Vec<Target>,
}

impl Glass {
    pub fn new(gl: &Rc<Gl>, format: TexFormat) -> Result<Glass, String> {
        let sizes = scene::pyramid(scene::WIDTH, scene::HEIGHT, 3);
        let backdrop = Target::new(gl, (scene::WIDTH, scene::HEIGHT), format)?;
        let down = sizes
            .iter()
            .map(|&s| Target::new(gl, s, format))
            .collect::<Result<Vec<_>, _>>()?;
        // back up: 1/4, then 1/2 (the composite samples the 1/2)
        let up = sizes[..sizes.len() - 1]
            .iter()
            .rev()
            .map(|&s| Target::new(gl, s, format))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Glass {
            format,
            backdrop,
            down,
            up,
        })
    }

    /// Bytes of its textures (4 or 8 per pixel).
    pub fn bytes(&self) -> u64 {
        let bpp = match self.format {
            TexFormat::Rgba8 => 4,
            TexFormat::Rgba16f => 8,
        };
        std::iter::once(&self.backdrop)
            .chain(&self.down)
            .chain(&self.up)
            .map(|t| u64::from(t.tex.width) * u64::from(t.tex.height) * bpp)
            .sum()
    }

    pub fn backdrop(&self) -> &Framebuffer {
        &self.backdrop.fbo
    }
}

pub struct Renderer {
    gl: Rc<Gl>,
    p: Programs,
    poster: Texture,
    glyphs: Texture,
    cards: Mesh,
    text: Mesh,
    panels: Mesh,
    scratch: Vec<f32>,
}

const CLEAR: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

impl Renderer {
    pub fn new(gl: &Rc<Gl>, programs: Programs) -> Result<Renderer, String> {
        let poster =
            Texture::with_pixels(gl, (scene::POSTER, scene::POSTER), &scene::poster_pixels())?;
        let glyphs = Texture::with_pixels(
            gl,
            (scene::GLYPHS_W, scene::GLYPHS_H),
            &scene::glyph_pixels(),
        )?;
        Ok(Renderer {
            gl: Rc::clone(gl),
            p: programs,
            poster,
            glyphs,
            cards: Mesh::new(gl, &scene::ATTRIBUTES),
            text: Mesh::new(gl, &scene::ATTRIBUTES),
            panels: Mesh::new(gl, &scene::ATTRIBUTES),
            scratch: Vec::new(),
        })
    }

    fn quads(&mut self, which: Which, quads: &[Quad], dst: &Framebuffer) {
        scene::vertices(quads, &mut self.scratch);
        let (prog, mesh) = match which {
            Which::Cards => (&self.p.card, &mut self.cards),
            Which::Text => (&self.p.text, &mut self.text),
            Which::Panels => (&self.p.glass, &mut self.panels),
        };
        mesh.upload(&self.scratch);
        prog.program.bind();
        prog.program
            .set_vec2(prog.view, dst.width as f32, dst.height as f32);
        mesh.draw();
    }

    /// (a) a flat full-screen fill: a clear, its color changing with time.
    pub fn fill(&self, dst: &Framebuffer, t: f64) {
        dst.bind();
        let c = (0.5 + 0.5 * (t * 2.0).sin()) as f32;
        self.gl.clear([0.1 * c, 0.2 + 0.3 * c, 0.4, 1.0]);
    }

    /// (b) the UI-like scene: background, cards, text.
    pub fn ui(&mut self, dst: &Framebuffer, t: f64) {
        dst.bind();
        self.gl.clear(CLEAR);
        let bg = &self.p.background;
        bg.program.bind();
        bg.program.set_float(bg.time, t as f32);
        self.gl.draw_fullscreen();
        let s = scene::ui_scene(t);
        self.gl.blend(true);
        self.poster.bind();
        self.quads(Which::Cards, &s.cards, dst);
        self.glyphs.bind();
        self.quads(Which::Text, &s.text, dst);
        self.gl.blend(false);
    }

    /// The moving picture standing in for video.
    pub fn pattern(&self, dst: &Framebuffer, t: f64) {
        dst.bind();
        self.gl.clear(CLEAR);
        let p = &self.p.pattern;
        p.program.bind();
        p.program.set_float(p.time, t as f32);
        self.gl.draw_fullscreen();
    }

    fn pass(&self, prog: &Prog, src: &Texture, dst: &Framebuffer, step: f32) {
        dst.bind();
        self.gl.clear(CLEAR);
        prog.program.bind();
        prog.program.set_vec2(
            prog.step,
            step / src.width.max(1) as f32,
            step / src.height.max(1) as f32,
        );
        src.bind();
        self.gl.draw_fullscreen();
    }

    /// The pyramid: down to 1/2, 1/4, 1/8 of the backdrop, and up again to 1/4 and 1/2.
    pub fn blur(&self, g: &Glass) {
        let mut src = &g.backdrop.tex;
        for t in &g.down {
            self.pass(&self.p.down, src, &t.fbo, 1.0);
            src = &t.tex;
        }
        for t in &g.up {
            self.pass(&self.p.up, src, &t.fbo, 0.5);
            src = &t.tex;
        }
    }

    /// The frame: the backdrop as is, and `n` glass panels over it reading the blurred 1/2.
    pub fn composite(&mut self, g: &Glass, dst: &Framebuffer, n: usize, t: f64) {
        self.copy(&g.backdrop.tex, dst);
        let Some(blurred) = g.up.last() else {
            return;
        };
        blurred.tex.bind();
        self.gl.blend(true);
        self.quads(Which::Panels, &scene::panels(n, t), dst);
        self.gl.blend(false);
    }

    /// `src` over all of `dst`, as is.
    pub fn copy(&self, src: &Texture, dst: &Framebuffer) {
        dst.bind();
        self.gl.clear(CLEAR);
        self.p.copy.program.bind();
        src.bind();
        self.gl.draw_fullscreen();
    }
}

#[derive(Clone, Copy)]
enum Which {
    Cards,
    Text,
    Panels,
}
