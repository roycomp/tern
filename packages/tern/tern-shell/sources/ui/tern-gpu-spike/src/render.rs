// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The renderer: the programs, the two textures, and the passes the runs time (a fill, the
//! UI scene, a moving pattern, the blur chains of `blur`, the glass composite, a copy). Every
//! pass starts with a clear of its target, so V3D doesn't load the target's old contents
//! into its tiles (a tiler stores and loads whole tiles; a clear makes the load
//! unnecessary); a blur restricted to regions invalidates its targets instead, since a clear
//! would make V3D render every tile. Only the last pass of a frame writes the scanout
//! buffer; nothing ever samples it, except the readback step, which measures what that
//! costs.

use std::rc::Rc;
use std::time::Instant;

use crate::blur::{self, Buf, Chain, Filter, Region};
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

    /// A chain's target: `down` holds 1/2, 1/4, 1/8; `up` 1/4, then 1/2.
    fn target(&self, b: Buf) -> Option<&Target> {
        match b {
            Buf::Backdrop => Some(&self.backdrop),
            Buf::Down(n) => self.down.get(usize::try_from(n).ok()?.checked_sub(1)?),
            Buf::Up(n) => self
                .up
                .get(self.up.len().checked_sub(usize::try_from(n).ok()?)?),
        }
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

    /// `src` filtered into `dst`: all of it (cleared first), or only `regions` (1080p
    /// pixels, taken to `dst`'s level), the rest of it left undefined.
    fn pass(
        &self,
        prog: &Prog,
        src: &Texture,
        dst: &Framebuffer,
        step: f32,
        regions: Option<(&[Region], u32)>,
    ) {
        match regions {
            None => {
                dst.bind();
                self.gl.clear(CLEAR);
            }
            Some(_) => dst.bind_invalidated(),
        }
        prog.program.bind();
        prog.program.set_vec2(
            prog.step,
            step / src.width.max(1) as f32,
            step / src.height.max(1) as f32,
        );
        src.bind();
        match regions {
            None => self.gl.draw_fullscreen(),
            Some((rs, level)) => {
                for r in rs {
                    let r = r.at_level(level, (dst.width, dst.height));
                    if r.w == 0 || r.h == 0 {
                        continue;
                    }
                    self.gl.scissor(Some((r.x, r.y, r.w, r.h)));
                    self.gl.draw_fullscreen();
                }
                self.gl.scissor(None);
            }
        }
    }

    /// Phase 1's blur: down to 1/2, 1/4, 1/8 of the backdrop, and up again to 1/4 and 1/2.
    pub fn blur(&self, g: &Glass) {
        self.blur_chain(g, &blur::full(), None);
    }

    /// A chain's passes in order, over all of each target, or only over `regions`.
    pub fn blur_chain(&self, g: &Glass, chain: &Chain, regions: Option<&[Region]>) {
        for p in &chain.passes {
            let (Some(src), Some(dst)) = (g.target(p.from), g.target(p.to)) else {
                continue;
            };
            let prog = match p.filter {
                Filter::Copy => &self.p.copy,
                Filter::Down => &self.p.down,
                Filter::Up => &self.p.up,
            };
            let regions = regions.map(|rs| (rs, p.to.level()));
            self.pass(prog, &src.tex, &dst.fbo, p.step, regions);
        }
    }

    /// The frame: the backdrop as is, and `n` glass panels over it reading phase 1's blurred
    /// 1/2.
    pub fn composite(&mut self, g: &Glass, dst: &Framebuffer, n: usize, t: f64) {
        self.composite_from(g, Buf::Up(1), dst, n, t);
    }

    /// The same, the panels reading `blurred` (a chain's `out`).
    pub fn composite_from(&mut self, g: &Glass, blurred: Buf, dst: &Framebuffer, n: usize, t: f64) {
        self.copy(&g.backdrop.tex, dst);
        let Some(blurred) = g.target(blurred) else {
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
