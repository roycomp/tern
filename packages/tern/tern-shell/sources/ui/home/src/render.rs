// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The GL renderer, the only GL user besides the bindings: EGL surfaceless (Mesa's render
//! node, V3D's on the Pi 5; the core owns the display, so Home opens no DRM node), a GLES 3
//! context current on the `ui` thread, the lent buffers imported once each as render targets,
//! and a frame:
//!
//! 1. **The ground** (`crate::ground`): Home's generated background and the backdrops over
//!    it, as sheets. The generated background is drawn once at the frame's size and kept;
//!    a backdrop is its picture, uploaded at the frame's size, drawn as it is (one texture
//!    read a pixel, nothing under an opaque one). For the glass, each sheet's blurred copy is
//!    made once (at a quarter of the frame's size, blurred as the frost says,
//!    `crate::frost::BlurPlan`: the dual filter, the spike's down passes and Home's own up
//!    pass) and again only when the frost changes: a backdrop's as soon as its picture is on
//!    the GPU, ahead of its cross-fade. What glass with only the ground beneath samples
//!    (level 0) is that copy, or while two sheets cross-fade their copies laid over each
//!    other at the quarter size (one pass, its levels of detail made again), never a blur a
//!    frame. With the blur off (`Scene::blur`, the `ui.glass_blur` switch) nothing is
//!    blurred and no levels of detail are made: level 0 is the ground laid at half the
//!    frame's size, again only when it changes. Glass over playing video plugs in here: the
//!    tapped picture as a sheet, as the probe does (`ui/probe/src/gles.rs`); v1 draws its
//!    glass over video as the design's still fallback instead.
//! 2. **The captures** the frame's glass needs (`crate::levels`: glass over other glass or
//!    words samples what is beneath it), each only if what it holds changed: the ground and
//!    the draws beneath drawn again into a target of their own, scissored to the capture's
//!    region, at half the frame's size (filtered down to a quarter) for little frost or
//!    straight at a quarter for more, then blurred there as the sheets are, scissored; with
//!    the blur off at half the frame's size, unblurred. All before the frame: its own render
//!    pass is never broken to read what it drew.
//! 3. **Into the lent buffer:** the ground (or transparent while a file plays), then the
//!    draws in order, each layer's shapes and its glyphs, blended premultiplied, the glass of
//!    each level sampling its texture, a picture its own (a square picture through a small
//!    program of its own, `shaders::PLAIN_FS`).
//!
//! **A pane's turn** (Settings coming in over Home, or going: `crate::once`): what lies
//! beneath the pane is blurred once, ahead, while nothing moves (`Painter::turn_ahead`), and
//! each frame of the turn lays the pane's capture from that and draws the pane's glass in
//! parts, its rim by the glass's program and its flat inside by a small one. A frame that
//! what was made ahead does not hold is drawn as above, whole.
//!
//! **The programs.** The shapes have a program for each group of kinds (flat ones,
//! pictures, glass, ratings: `shaders::Group`) and each curve of the output, the curve a
//! constant in it; the plain pictures, the text and the flat inside of a turning pane's
//! glass one a curve. A draw call is drawn in runs, one for each run of one group's shapes.
//! One program that switched on the kind and the curve for every pixel took a fifth more of
//! the Pi 5's GPU (7.39 ms a frame against 6.09 over 2970 frames, none differing;
//! 2026-12-20). A program is compiled by the driver when it is first drawn with, a tenth of
//! a second for a handful on the Pi, so none is first drawn with by a moving frame: sRGB's
//! (every capture's, and an SDR frame's) and the three full-screen ones are made and drawn
//! once with the renderer, before the first frame, fewer and smaller than the six there
//! were; PQ's and HLG's after the first frame, one a turn of the loop while nothing moves
//! (`Painter::warm_more`: a key pressed meanwhile waits for one program). A frame through a
//! curve whose programs are not all there yet (the output in HDR from the start) makes them
//! itself, and they are noted (`made_late`) and said in the journal. A program the driver
//! refuses is said once and its curve not tried again (the flat inside's alone a curve does
//! without). Each program keeps its uniforms: one that has not changed is not sent again.
//!
//! The library's pictures are textures of their own (`crate::pictures` decides which, and
//! when: at most two uploaded a frame, the rest let go past their budget), uploaded from the
//! core's premultiplied RGBA as they are and sampled with plain linear filtering: each is
//! asked at the size it is drawn at. Whether one is opaque all over is noted as it is
//! uploaded (what an opaque backdrop covers isn't drawn).
//!
//! Each frame is timed on the GPU (a timer query, read when it is ready, never waited for),
//! by pass while the debug overlay asks (`Painter::time_passes`: V3D's timer flushes its work
//! at each query, so only then), counted ([`FrameStats`]), and ends with a native fence for
//! the core.

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::os::fd::AsFd;
use std::rc::Rc;
use std::time::Instant;

use tern_api::library::Image;

use crate::prepare::Prepared;
use tern_api::plane::Transfer;
use tern_api::plane::gpu::{BufferId, BufferSet};

use crate::candidate::Candidate;
use crate::frost::blur_plan;
use crate::glass;
use crate::ground::{self, Ground, Sheet, sheet_key};
use crate::levels::{self, Draw, Fresh, Kept, MAX_CAPTURES, Plan, Rect, SHARP_FROST, What};
use crate::once::{self, Marks, Picture as Beneath, Sig};
use crate::paint::{FrameStats, GpuTime, Painter, Passes, Rendered};
use crate::scene::{
    Backdrop, GLYPH_ATTRIBUTES, GLYPH_FLOATS, Kind, SHAPE_ATTRIBUTES, SHAPE_FLOATS, Scene, Shape,
    Turn, VIEW_H, VIEW_W, add_glyph_vertices, add_shape_part, add_shape_vertices, shape_vertices,
};
use crate::shaders::{self, Group};
use crate::still::{self, Still, Use};
use crate::sys::egl::{Context, Display, DmaPlane, Egl};
use crate::sys::gl::{
    self, Framebuffer, Gl, Mesh, Program, Query, Renderbuffer, Sampler, TexFormat, Texture, Uniform,
};
use crate::sys::readback::Readback;
use crate::text::Fonts;

/// Frames whose GPU time hasn't come back yet, at most.
const QUERIES: usize = 8;
const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
const CLEAR: [f32; 4] = [0.0; 4];
/// The blur's up passes reach half a source texel (the spike's phase 1 step).
const UP_STEP: f32 = 0.5;
/// The sheets' blurred copies kept at most (each 1.4 MB): the cross-fade's two, the next
/// hero's, the generated background's, and a few back.
const PLATES: usize = 6;

/// A program and the uniforms Home sets.
struct Prog {
    program: Program,
    fb: Uniform,
    transfer: Uniform,
    alpha: Uniform,
    fade: Uniform,
    step: Uniform,
    weight: Uniform,
    frost: Uniform,
    /// What its uniforms were last given, by their bits: a program keeps a uniform's value,
    /// so one that is the same is not sent again (a frame's draws change programs 38 times
    /// and four of five would send what the program has already).
    sent: Sent,
}

/// A program's uniforms as last sent (`Prog::sent`).
#[derive(Default)]
struct Sent {
    fb: Cell<Option<(u32, u32)>>,
    alpha: Cell<Option<u32>>,
    fade: Cell<Option<(u32, u32)>>,
    frost: Cell<Option<u32>>,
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
        // the design's size never changes: sent once (a program without it takes none)
        let view = program.uniform("u_view");
        program.bind();
        program.set_vec2(view, VIEW_W, VIEW_H);
        Ok(Prog {
            fb: program.uniform("u_fb"),
            transfer: program.uniform("u_transfer"),
            alpha: program.uniform("u_alpha"),
            fade: program.uniform("u_fade"),
            step: program.uniform("u_step"),
            weight: program.uniform("u_weight"),
            frost: program.uniform("u_frost"),
            program,
            sent: Sent::default(),
        })
    }

    /// For a draw into a target `fb` pixels in size (bound: so for the three below).
    fn set_fb(&self, fb: (u32, u32)) {
        if self.sent.fb.replace(Some(fb)) != Some(fb) {
            self.program.set_vec2(self.fb, fb.0 as f32, fb.1 as f32);
        }
    }

    /// A layer's opacity and fade.
    fn set_layer(&self, alpha: f32, fade: (f32, f32)) {
        let a = alpha.to_bits();
        if self.sent.alpha.replace(Some(a)) != Some(a) {
            self.program.set_float(self.alpha, alpha);
        }
        let f = (fade.0.to_bits(), fade.1.to_bits());
        if self.sent.fade.replace(Some(f)) != Some(f) {
            self.program.set_vec2(self.fade, fade.0, fade.1);
        }
    }

    fn set_frost(&self, frost: f32) {
        let f = frost.to_bits();
        if self.sent.frost.replace(Some(f)) != Some(f) {
            self.program.set_float(self.frost, frost);
        }
    }
}

/// What is kept for a pane's turn (`crate::once`).
struct Once {
    /// What lies beneath the pane, blurred as its glass samples it: the pictures of
    /// `once::Picture::ALL` that a turn mixes, each made when first wanted, with what it
    /// holds (`once::sigs`; none: nothing yet).
    held: [Option<(Target, Option<Sig>)>; 4],
    /// A frame of the turn's own vertices: the pane's glass in parts (its rim's four
    /// strips, then its inside), then the scrim's four strips round that inside.
    mesh: Mesh,
    scratch: Vec<f32>,
}

/// The programs that draw through one curve of the output (0 sRGB, 1 PQ, 2 HLG; the curve a
/// constant in each, `shaders::with_transfer`): the shapes' by group of kinds, the plain
/// one, the text's and the glass's flat inside.
struct Curve {
    /// The shapes' program for each group, by `Group::index`.
    groups: Vec<Prog>,
    plain: Prog,
    text: Prog,
    /// A box-like glass's flat inside (`shaders::glass_inside_fs`): a pane's in its turn
    /// (`crate::once`). None where the driver refused it: the turn's frames are then drawn
    /// whole, and nothing else needs it.
    inside: Option<Prog>,
}

impl Curve {
    /// Of its programs in their order ([`CURVE_PROGS`]; the last, the flat inside's, may be
    /// missing).
    fn of(mut progs: Vec<Prog>) -> Option<Curve> {
        let inside = match progs.len() {
            INSIDE => None,
            CURVE_PROGS => progs.pop(),
            _ => return None,
        };
        let text = progs.pop()?;
        let plain = progs.pop()?;
        Some(Curve {
            groups: progs,
            plain,
            text,
            inside,
        })
    }

    /// Its programs in their order.
    fn progs(&self) -> impl Iterator<Item = &Prog> {
        self.groups
            .iter()
            .chain([&self.plain, &self.text])
            .chain(self.inside.as_ref())
    }
}

/// What a program's first draw is made of ([`Renderer::first_draw`]).
#[derive(Clone, Copy, PartialEq)]
enum FirstDraw {
    /// A full-screen program's own triangle.
    Full,
    /// Three shape vertices at one point.
    Shape,
    /// Three glyph vertices at one point.
    Glyph,
}

impl FirstDraw {
    /// For program `i` of a curve.
    fn of(i: usize) -> FirstDraw {
        if i == TEXT {
            FirstDraw::Glyph
        } else {
            FirstDraw::Shape
        }
    }
}

/// The programs of a curve: its groups', then the plain one, the text's and the glass's flat
/// inside's.
const CURVE_PROGS: usize = Group::ALL.len() + 3;
/// The text's place among them, and the glass's flat inside's: the last, which a curve can
/// do without.
const TEXT: usize = Group::ALL.len() + 1;
const INSIDE: usize = CURVE_PROGS - 1;
/// The curves' names, for the log.
const CURVES: [&str; 3] = ["sRGB", "PQ", "HLG"];

/// Program `i` of a curve's ([`CURVE_PROGS`]) for curve `t`, and what it is called.
fn curve_prog(gl: &Rc<Gl>, t: usize, i: usize) -> Result<(Prog, String), String> {
    let curve = CURVES.get(t).copied().unwrap_or("?");
    let transfer = i32::try_from(t).unwrap_or(0);
    match Group::ALL.get(i) {
        Some(g) => {
            let name = format!("{curve} {g:?}").to_lowercase();
            let fs = shaders::group_fs(*g, transfer)
                .ok_or("the shape shader's text has changed under its groups")?;
            let p = Prog::build(gl, &name, shaders::SHAPE_VS, &fs, &["u_blur", "u_pic"])?;
            Ok((p, name))
        }
        None if i == Group::ALL.len() => {
            let name = format!("{curve} plain").to_lowercase();
            let fs = shaders::with_transfer(shaders::PLAIN_FS, transfer);
            let p = Prog::build(gl, &name, shaders::SHAPE_VS, &fs, &["u_pic"])?;
            Ok((p, name))
        }
        None if i == TEXT => {
            let name = format!("{curve} text").to_lowercase();
            let fs = shaders::with_transfer(shaders::TEXT_FS, transfer);
            let p = Prog::build(gl, &name, shaders::TEXT_VS, &fs, &["u_atlas"])?;
            Ok((p, name))
        }
        None if i == INSIDE => {
            let name = format!("{curve} glass inside").to_lowercase();
            let fs = shaders::glass_inside_fs(transfer);
            let p = Prog::build(gl, &name, shaders::SHAPE_VS, &fs, &["u_blur", "u_pic"])?;
            // the normal's z, given at run time so that the compiler can't fold the
            // light's `normalize` the glass's own program computes (`glass_inside_fs`)
            p.program.bind();
            p.program.set_float(p.weight, 1.0);
            Ok((p, name))
        }
        None => Err(format!("no program {i} of a curve")),
    }
}

/// What there is to say where the driver refused a curve's program of the glass's flat inside.
fn without_inside(curve: &str, why: &str) -> String {
    format!(
        "FAILED making {curve}'s program of the glass's flat inside: {why}; each frame of a \
         pane's turn through {curve} is drawn whole"
    )
}

/// The pixels of a target `fb` big (x0, y0, x1, y1, the last exclusive) where glass shape
/// `s` is flat: past its corners and the lens's soft zone, where its own program comes to
/// what the small one computes (`shaders::glass_inside_fs`: one sample, the material, no
/// outline and no lens), so the small one draws them. None for glass that samples nothing
/// (`b`), a capsule, or one too small to have an inside.
fn flat_inside(s: &Shape, fb: (u32, u32)) -> Option<[u32; 4]> {
    if s.kind != Kind::Glass || s.b >= 0.5 || s.opacity <= 0.0 {
        return None;
    }
    let inset = shaders::glass_inside_inset(s.w, s.h, s.radius)?;
    let (_, px) = once::snapped(once::parts(s, inset).1, fb);
    (px[2] > px[0] && px[3] > px[1]).then_some(px)
}

/// A run of a draw call's vertices drawn with one program: a run of shapes of one group, or
/// a call's glyphs.
#[derive(Clone, Copy, Debug)]
struct Seg {
    group: Option<Group>,
    first: usize,
    count: usize,
}

/// A texture and the framebuffer drawing into it.
struct Target {
    tex: Texture,
    fbo: Framebuffer,
    /// Its bytes, its levels of detail included.
    bytes: u64,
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
        let texel: u64 = match format {
            TexFormat::Rgba8 => 4,
            TexFormat::Rgba16f => 8,
        };
        let base = u64::from(size.0) * u64::from(size.1) * texel;
        let bytes = if levels > 1 { base * 4 / 3 } else { base };
        Ok(Target { tex, fbo, bytes })
    }

    /// Cleared once, as it is made (opaque black, the scissor off): for a target that is
    /// drawn into under a scissor and read beyond what was drawn (`Renderer::capture`), so
    /// that nothing read from it is ever what the driver happened to leave in new memory.
    fn cleared(self, gl: &Gl) -> Target {
        self.fbo.bind();
        gl.scissor(None);
        gl.clear(BLACK);
        self
    }
}

/// The floats a vertex buffer holding `len` is uploaded at: whole pages (1024 floats are
/// 4096 bytes), one at least.
pub(crate) fn paged(len: usize) -> usize {
    len.max(1).next_multiple_of(1024)
}

/// The frame's size divided by `d`, rounded up.
fn part(d: u32) -> (u32, u32) {
    ((VIEW_W as u32).div_ceil(d), (VIEW_H as u32).div_ceil(d))
}

/// The blur's own targets, going down: 1/8 and 1/16 of the frame.
struct Scratch {
    eighth: Target,
    sixteenth: Target,
}

/// A sheet's blurred copy (`crate::ground`): at a quarter of the frame's size, with its levels
/// of detail, for a frost; the frame it was last used in.
struct Plate {
    key: u64,
    frost: f32,
    target: Target,
    used: u64,
}

/// What glass with only the ground beneath samples (level 0).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Zero {
    /// One sheet's blurred copy, by its key.
    Plate(u64),
    /// The cross-fading sheets' copies laid over each other.
    Mixed,
    /// The blur off: the ground at half the frame's size.
    Sharp,
}

/// A capture's targets (`crate::levels`): what the glass of its level samples, at a quarter
/// of the frame's size (blurred), or with the blur off at half (made when first needed); what
/// it holds.
struct Level {
    target: Target,
    sharp: Option<Target>,
    kept: Option<Kept>,
}

/// A lent buffer, imported: the render target over its dma-buf.
struct Slot {
    id: BufferId,
    fbo: Framebuffer,
    _rb: Renderbuffer,
}

/// A library picture on the GPU.
struct Picture {
    tex: Texture,
    /// Opaque all over (no pixel's alpha under 255).
    opaque: bool,
    /// A picture with clear parts (a logo): its shadow ([`crate::silhouette`]), made once
    /// as it is uploaded, for a shape of [`Fit::Shadow`].
    shadow: Option<Texture>,
}

/// A frame's timer queries: the whole frame, or each pass; and the renderer's CPU time
/// inside them, ms.
enum Timing {
    Total(Query, f64),
    Passes([Query; 3], f64),
}

/// The counts of a frame as it is drawn (cells: the drawing methods take `&self`).
#[derive(Default)]
struct Counts {
    draws: Cell<u32>,
    shapes: Cell<u32>,
    glass: Cell<u32>,
    captures: Cell<u32>,
    passes: Cell<u32>,
    sheets: Cell<u32>,
    kept: Cell<u32>,
}

fn add(c: &Cell<u32>, n: u32) {
    c.set(c.get().saturating_add(n));
}

pub struct Renderer {
    display: Rc<Display>,
    gl: Rc<Gl>,
    background: Prog,
    down: Prog,
    up: Prog,
    /// The programs by curve of the output (0 sRGB, 1 PQ, 2 HLG). sRGB's are made with the
    /// renderer (the captures and an SDR frame draw with them), the others at rest after
    /// the first frame, one program a call (`warm_more`), or by the first frame that needs
    /// them where the output has that curve before then.
    curves: [Option<Curve>; 3],
    /// Each curve's programs so far, while they are made one a call (`warm_more`, or the
    /// frame that needs them); a frame through one curve leaves another's as they are.
    making: [Vec<Prog>; 3],
    /// Why a curve's programs can't be made (the driver refused one): it is not tried
    /// again, what was made of it stays, and each frame through it fails with this.
    failed: [Option<String>; 3],
    /// The programs a frame had to make (its number), for want of time at rest before it:
    /// the audit prints them, and none is made after the first frame where the loop came to
    /// rest once.
    late: Vec<(String, u64)>,
    /// What there is to say since the last [`Painter::take_lines`].
    said: Vec<String>,
    /// The ways of drawing that are not shipped (`crate::candidate`): none, outside the
    /// tests.
    candidate: Candidate,
    /// A pane's turn's (`crate::once`); none until a turn is first prepared.
    once: Option<Once>,
    /// The frames a turn's two blurred pictures were laid for (the tests').
    turned: u32,
    /// The tests': a program (curve, place among its programs) made out to be refused.
    #[cfg(test)]
    refuse: Option<(usize, usize)>,
    /// Small targets of each format Home draws into, to draw a new program into once.
    warm_targets: Vec<Target>,
    /// What the glass reads its texture with: through its levels of detail (the rim's soft
    /// taps); none where the levels can't be made (the rim then reads level 0).
    trilinear: Option<Sampler>,
    atlas: Texture,
    /// What the blurred targets are made of: 16-bit float, else 8-bit.
    format: TexFormat,
    /// Every shape of the frame in one buffer, uploaded once a frame: the pictures over the
    /// background, then each draw call's.
    shapes: Mesh,
    /// Every glyph of the frame in one buffer, likewise.
    glyphs: Mesh,
    /// Each draw call's runs (`levels::Plan::draws`, by index): from which of `segs` to
    /// which, and the first of its shapes in its layer (a part of a call is drawn by its
    /// shapes' places in the call: `draw_one`).
    draw_at: Vec<(usize, usize, usize)>,
    /// The frame's runs: where each one's vertices are in its buffer.
    segs: Vec<Seg>,
    /// Where each picture over the background has its vertices in `shapes`, as the scene
    /// has them.
    back_at: Vec<(usize, usize)>,
    /// A quad over the whole frame (its texture from corner to corner): a sheet's copy laid.
    full: Mesh,
    /// A sheet's picture at full opacity, for its blurred copy.
    one: Mesh,
    /// The library's pictures, by the store's numbers (`crate::pictures`).
    pictures: HashMap<u32, Picture>,
    scratch: Vec<f32>,
    glyph_scratch: Vec<f32>,
    /// The generated background at the frame's size, made once a size.
    generated: Option<Target>,
    blur: Option<Scratch>,
    plates: Vec<Plate>,
    /// Targets made at the start for what is first needed in the middle of a move: the
    /// sheets' copies and the cross-fade's level 0 (`make_spares`).
    spare_plates: Vec<Target>,
    spare_mixed: Option<Target>,
    /// The still part's copy for the lent buffers' size, made when they are imported.
    spare_still: Option<Target>,
    /// Level 0 while sheets cross-fade (their copies laid), and what it holds.
    mixed: Option<(Target, u64)>,
    /// Level 0 with the blur off, and what it holds.
    sharp0: Option<(Target, u64)>,
    zero: Option<Zero>,
    /// Where a capture is drawn at half the frame's size before it is filtered down.
    half: Option<Target>,
    /// The captures' targets, made at the start: as many captures as there are.
    levels: Vec<Level>,
    /// The frame's still part (`crate::still`): its copy at the frame's size, what it holds.
    still: Option<(Target, Still)>,
    /// The size of the last frame drawn (`settle` copies at it).
    last_fb: Option<(u32, u32)>,
    /// The last frame's running signatures (`still::running`).
    last_running: Vec<u64>,
    /// What the last screenshot's frame asked of the GPU.
    offscreen_stats: FrameStats,
    slots: Vec<Slot>,
    free_queries: Vec<Query>,
    pending: VecDeque<Timing>,
    /// Each frame timed by pass (the overlay's).
    by_pass: bool,
    frame_no: u64,
    counts: Counts,
    /// The audit's target, kept from one measured frame to the next (`measure`).
    measured: Option<Target>,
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
        Renderer::on(display, gl, fonts)
    }

    /// A second renderer on this one's context, with programs, targets and kept state of
    /// its own: the audit draws the same frames with both and compares them
    /// (`crate::audit`). They share the thread, the context and what the wrapper remembers
    /// of its binds.
    #[cfg(test)]
    pub(crate) fn second_gl(&self) -> Result<(), String> {
        Gl::load(self.gl.context()).map(|_| ())
    }

    #[cfg(test)]
    pub(crate) fn twin(&self, fonts: &Fonts) -> Result<Renderer, String> {
        Renderer::on(Rc::clone(&self.display), Rc::clone(&self.gl), fonts).map(|(r, _)| r)
    }

    /// The renderer on a context that is current on this thread.
    fn on(
        display: Rc<Display>,
        gl: Rc<Gl>,
        fonts: &Fonts,
    ) -> Result<(Renderer, Vec<String>), String> {
        let t0 = Instant::now();
        let build = |name: &str, vs: &str, fs: &str, samplers: &[&str]| {
            Prog::build(&gl, name, vs, fs, samplers)
        };
        let background = build("background", glass::FULL_VS, shaders::BACKGROUND_FS, &[])?;
        let mut srgb = Vec::with_capacity(CURVE_PROGS);
        let mut inside_refused = None;
        for i in 0..CURVE_PROGS {
            match curve_prog(&gl, 0, i) {
                Ok((p, _)) => srgb.push(p),
                Err(why) if i == INSIDE => inside_refused = Some(why),
                Err(why) => return Err(why),
            }
        }
        let srgb = Curve::of(srgb).ok_or("a curve's programs")?;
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
            "gl: EGL {}.{} surfaceless, {}, renderer {}; {} programs in {compiled:.1} ms; \
             timer queries {}; native fences {}",
            display.version.0,
            display.version.1,
            gl.string(gl::VERSION),
            gl.string(gl::RENDERER),
            CURVE_PROGS + 3,
            if gl.has_timer() { "yes" } else { "no" },
            if display.has("EGL_ANDROID_native_fence_sync") {
                "yes"
            } else {
                "no"
            },
        )];
        if let Some(why) = inside_refused {
            lines.push(without_inside(CURVES[0], &why));
        }
        // 16-bit float keeps the dark gradients from banding; 8-bit where it can't be drawn;
        // the levels of detail tried once
        gl.take_error();
        let (format, probe) = match Target::with_levels(&gl, part(4), TexFormat::Rgba16f, LEVELS) {
            Ok(t) => (TexFormat::Rgba16f, t),
            Err(_) => (
                TexFormat::Rgba8,
                Target::with_levels(&gl, part(4), TexFormat::Rgba8, LEVELS)?,
            ),
        };
        probe.fbo.bind();
        gl.clear(BLACK);
        probe.tex.make_mipmaps();
        let mut trilinear = Some(Sampler::trilinear(&gl));
        if let Some(e) = gl.take_error() {
            // the levels of detail couldn't be made (a format the driver can't make them
            // for): the glass reads level 0 alone
            trilinear = None;
            lines.push(format!(
                "the glass's levels of detail: GL error {e:#06x}; its rim reads level 0"
            ));
        }
        drop(probe);
        let blur = Scratch {
            eighth: Target::new(&gl, part(8), format)?.cleared(&gl),
            sixteenth: Target::new(&gl, part(16), format)?.cleared(&gl),
        };
        let mut full = Mesh::new(&gl, &SHAPE_ATTRIBUTES);
        let mut quad = Vec::new();
        shape_vertices(
            &[Shape::new(Kind::Picture, 0.0, 0.0, VIEW_W, VIEW_H, 0.0)],
            &mut quad,
        );
        full.upload(&quad);
        let one = Mesh::new(&gl, &SHAPE_ATTRIBUTES);
        let shapes = Mesh::new(&gl, &SHAPE_ATTRIBUTES);
        let glyphs = Mesh::new(&gl, &GLYPH_ATTRIBUTES);
        lines.push(format!(
            "the ground: the generated background drawn once, each sheet blurred once into {} \
             targets (again only when the frost changes), cross-fades laid from them",
            format.name()
        ));
        let mut r = Renderer {
            background,
            down,
            up,
            curves: [Some(srgb), None, None],
            making: [Vec::new(), Vec::new(), Vec::new()],
            failed: [None, None, None],
            late: Vec::new(),
            said: Vec::new(),
            candidate: Candidate::default(),
            once: None,
            turned: 0,
            #[cfg(test)]
            refuse: None,
            warm_targets: Vec::new(),
            trilinear,
            atlas,
            format,
            shapes,
            glyphs,
            draw_at: Vec::new(),
            segs: Vec::new(),
            back_at: Vec::new(),
            full,
            one,
            pictures: HashMap::new(),
            scratch: Vec::new(),
            glyph_scratch: Vec::new(),
            generated: None,
            blur: Some(blur),
            plates: Vec::new(),
            spare_plates: Vec::new(),
            spare_mixed: None,
            spare_still: None,
            mixed: None,
            sharp0: None,
            zero: None,
            half: None,
            levels: Vec::new(),
            still: None,
            last_fb: None,
            last_running: Vec::new(),
            offscreen_stats: FrameStats::default(),
            slots: Vec::new(),
            free_queries: Vec::new(),
            pending: VecDeque::new(),
            by_pass: false,
            frame_no: 0,
            counts: Counts::default(),
            measured: None,
            display,
            gl,
        };
        if let Err(e) = r.make_spares() {
            // made when first needed instead, as before
            lines.push(format!("targets ahead: {e}; made as they are needed"));
        }
        match r.warm() {
            Ok(ms) => lines.push(format!(
                "each sRGB program drawn once into each kind of target, blended and not, in \
                 {ms:.1} ms; PQ's and HLG's are made at rest after the first frame"
            )),
            Err(e) => lines.push(format!(
                "the programs' first draws: {e}; each is compiled when first drawn"
            )),
        }
        lines.push(match r.make_levels() {
            Ok(()) => format!(
                "glass over glass: up to {} captures, each made again only when what is \
                 beneath it changes",
                r.levels.len()
            ),
            Err(e) => format!(
                "glass over glass: {} captures of {MAX_CAPTURES} ({e}); glass above them \
                 samples the ground",
                r.levels.len()
            ),
        });
        Ok((r, lines))
    }

    /// The targets that were made in the middle of a move before: a copy for each sheet the
    /// ground can hold at once, and the cross-fade's level 0. A target's memory is the
    /// driver's from the moment it is made (V3D allocates the buffer with the texture), so
    /// making them here is all it takes. The frame-sized ones wait for the buffers' size
    /// (`make_frame_spares`).
    fn make_spares(&mut self) -> Result<(), String> {
        while self.plates.len() + self.spare_plates.len() < PLATES {
            let t = Target::with_levels(&self.gl, part(4), self.format, LEVELS)?;
            self.spare_plates.push(t);
        }
        if self.mixed.is_none() && self.spare_mixed.is_none() {
            self.spare_mixed = Some(Target::with_levels(&self.gl, part(4), self.format, LEVELS)?);
        }
        Ok(())
    }

    /// The frame-sized targets for frames of `fb`: the generated background (drawn here, as
    /// the first frame with it would) and the still part's copy. Where one can't be made it
    /// is tried again when first needed, as before.
    pub(crate) fn make_frame_spares(&mut self, fb: (u32, u32)) {
        if self.ensure_generated(fb).is_err() {
            self.generated = None;
        }
        let fits = |t: &Target| (t.tex.width, t.tex.height) == fb;
        let have = self.still.as_ref().is_some_and(|(t, _)| fits(t))
            || self.spare_still.as_ref().is_some_and(fits);
        if !have {
            self.spare_still = Target::new(&self.gl, fb, TexFormat::Rgba8).ok();
        }
    }

    /// The programs made with the renderer (the full-screen ones and sRGB's) drawn once
    /// each ([`Self::first_draw`]). Milliseconds it took.
    fn warm(&mut self) -> Result<f64, String> {
        let t0 = Instant::now();
        self.gl.take_error();
        self.prepare_first_draws()?;
        for p in [&self.background, &self.down, &self.up] {
            self.first_draw(p, FirstDraw::Full);
        }
        if let Some(c) = &self.curves[0] {
            for (i, p) in c.progs().enumerate() {
                self.first_draw(p, FirstDraw::of(i));
            }
        }
        match self.gl.take_error() {
            None => Ok(t0.elapsed().as_secs_f64() * 1000.0),
            Some(e) => Err(format!("GL error {e:#06x}")),
        }
    }

    /// What a first draw needs: a small target of each format Home draws into, and three
    /// vertices at one point in the shapes' spare buffer and in the glyphs' (drawn, nothing
    /// covered; a frame uploads its own glyphs before it draws any).
    fn prepare_first_draws(&mut self) -> Result<(), String> {
        if self.warm_targets.is_empty() {
            let mut formats = vec![TexFormat::Rgba8];
            if self.format != TexFormat::Rgba8 {
                formats.push(self.format);
            }
            for format in formats {
                self.warm_targets
                    .push(Target::new(&self.gl, (8, 8), format)?);
            }
        }
        self.scratch.clear();
        self.scratch.resize(3 * SHAPE_FLOATS, 0.0);
        self.one.upload(&self.scratch);
        self.glyph_scratch.clear();
        self.glyph_scratch.resize(3 * GLYPH_FLOATS, 0.0);
        self.glyphs.upload(&self.glyph_scratch);
        Ok(())
    }

    /// `p` drawn once, a triangle of no area, into a small target of each format Home draws
    /// into, blended and not: the driver compiles a program when it is first drawn with
    /// (V3D: `v3d_update_compiled_shaders`, from the draw; nothing at the link, Mesa 26.3.1
    /// `v3d_program.c:425`), which would otherwise be in the frame that first needs it.
    ///
    /// By V3D's key for a fragment shader (`v3d_program.c`, the key filled in
    /// `v3d_update_compiled_fs`) one compile serves every target Home has: the key holds no
    /// format for 8-bit and 16-bit float targets (`v3d_formats.c:148`: both blend in the
    /// tile buffer; the lent buffers are ARGB8888) and no blend state unless the blend is
    /// done in the shader. The formats and both blend states are drawn all the same, so that
    /// a driver that keys on them is covered too.
    fn first_draw(&self, p: &Prog, how: FirstDraw) {
        self.gl.scissor(None);
        self.atlas.bind();
        for t in &self.warm_targets {
            t.fbo.bind_invalidated();
            for blend in [false, true] {
                self.gl.blend(blend);
                p.program.bind();
                match how {
                    FirstDraw::Full => self.gl.draw_fullscreen(),
                    FirstDraw::Shape => self.one.draw(),
                    FirstDraw::Glyph => self.glyphs.draw(),
                }
            }
            self.gl.blend(false);
        }
        // the draws sent, so that the compile is now and not in the next frame
        self.gl.flush();
    }

    /// The next program of curve `t` made and drawn once; the curve is there once its last
    /// is. The program's name. One that can't be made is said once and remembered
    /// (`failed`): the curve is not tried again, and what was made of it stays.
    fn make_next(&mut self, t: usize) -> Result<String, String> {
        if let Some(why) = self.failed.get(t).and_then(Option::as_ref) {
            return Err(why.clone());
        }
        let i = self.making.get(t).map_or(0, Vec::len);
        let made =
            curve_prog(&self.gl, t, i).and_then(|made| self.prepare_first_draws().map(|()| made));
        #[cfg(test)]
        let made = if self.refuse == Some((t, i)) {
            Err("refused (the test's)".to_string())
        } else {
            made
        };
        let curve = CURVES.get(t).copied().unwrap_or("?");
        let (p, name) = match made {
            Ok((p, name)) => (Some(p), name),
            // the one a curve can do without
            Err(why) if i == INSIDE => {
                self.said.push(without_inside(curve, &why));
                (
                    None,
                    format!("{curve} glass inside (refused)").to_lowercase(),
                )
            }
            Err(why) => {
                self.said.push(format!(
                    "FAILED making {curve}'s program {} of {CURVE_PROGS}: {why}; nothing is drawn \
                     through {curve}",
                    i + 1
                ));
                if let Some(slot) = self.failed.get_mut(t) {
                    *slot = Some(why.clone());
                }
                return Err(why);
            }
        };
        if let Some(p) = &p {
            self.first_draw(p, FirstDraw::of(i));
        }
        let Some(progs) = self.making.get_mut(t) else {
            return Err(format!("no curve {t}"));
        };
        progs.extend(p);
        if i == INSIDE {
            let progs = std::mem::take(progs);
            if let Some(slot) = self.curves.get_mut(t) {
                *slot = Curve::of(progs);
            }
        }
        Ok(name)
    }

    /// The first curve whose programs are not all there and can still be made.
    fn curve_to_make(&self) -> Option<usize> {
        self.curves
            .iter()
            .zip(&self.failed)
            .position(|(curve, failed)| curve.is_none() && failed.is_none())
    }

    /// Curve `t`'s programs there for a frame that draws through it now: what `warm_more`
    /// has not made yet is made at once, noted (`late`) and said, so that the box's log
    /// shows a frame that compiled.
    fn ensure_curve(&mut self, t: usize) -> Result<(), String> {
        let mut made = Vec::new();
        let mut done = Ok(());
        while self.curves.get(t).is_some_and(Option::is_none) {
            match self.make_next(t) {
                Ok(name) => made.push(name),
                Err(why) => {
                    done = Err(why);
                    break;
                }
            }
        }
        if let (Some(first), Some(last)) = (made.first(), made.last()) {
            self.said.push(format!(
                "frame {} made {} programs itself ({first} to {last}): the output had this \
                 curve before they were made at rest",
                self.frame_no,
                made.len()
            ));
        }
        let frame = self.frame_no;
        self.late.extend(made.into_iter().map(|name| (name, frame)));
        done
    }

    /// The programs frames had to make (`late`).
    #[cfg(test)]
    pub(crate) fn made_late(&self) -> &[(String, u64)] {
        &self.late
    }

    /// The captures' targets: one at half the frame's size to draw in, and one at a quarter
    /// for each capture. Those made stay if one fails.
    fn make_levels(&mut self) -> Result<(), String> {
        self.half = Some(Target::new(&self.gl, part(2), TexFormat::Rgba8)?.cleared(&self.gl));
        while self.levels.len() < MAX_CAPTURES {
            let target =
                Target::with_levels(&self.gl, part(4), self.format, LEVELS)?.cleared(&self.gl);
            self.levels.push(Level {
                target,
                sharp: None,
                kept: None,
            });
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
        } else if region.is_none() {
            // the whole target is drawn over: cleared first, the driver need not load it.
            // Never under a scissor: a clear of part of a target is drawn as a quad, with
            // the scissor off (Mesa's st_cb_clear.c), which costs a tiler the scissor's
            // saving for the whole pass (v3d then loads and stores all of the target), and
            // the draw below covers the region's every pixel anyway (no blending).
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
        add(&self.counts.draws, 1);
        add(&self.counts.passes, 1);
        if blend {
            self.gl.blend(false);
        }
    }

    /// The blur for `frost` made in `quarter` (holding a picture at a quarter of the frame's
    /// size), through the scratch targets; only over `region` when one is given.
    fn blur_in(&self, quarter: &Target, frost: f32, region: Option<&Rect>) {
        let Some(b) = self.blur.as_ref() else {
            return;
        };
        let plan = blur_plan(frost);
        match plan.levels {
            0 => {}
            1 => {
                self.pass(&self.down, &quarter.tex, &b.eighth, 1.0, 1.0, region);
                self.pass(
                    &self.up,
                    &b.eighth.tex,
                    quarter,
                    UP_STEP,
                    plan.weight,
                    region,
                );
            }
            _ => {
                self.pass(&self.down, &quarter.tex, &b.eighth, 1.0, 1.0, region);
                self.pass(&self.down, &b.eighth.tex, &b.sixteenth, 1.0, 1.0, region);
                self.pass(
                    &self.up,
                    &b.sixteenth.tex,
                    &b.eighth,
                    UP_STEP,
                    plan.weight,
                    region,
                );
                self.pass(&self.up, &b.eighth.tex, quarter, UP_STEP, 1.0, region);
            }
        }
    }

    /// Home's generated background into the bound target, through the curve `transfer` says
    /// (0: sRGB as it is).
    fn generated_pass(&self, transfer: i32) {
        self.background.program.bind();
        self.background
            .program
            .set_int(self.background.transfer, transfer);
        self.gl.draw_fullscreen();
        add(&self.counts.draws, 1);
    }

    /// The generated background at the frame's size `fb`, made once a size.
    fn ensure_generated(&mut self, fb: (u32, u32)) -> Result<(), String> {
        if self
            .generated
            .as_ref()
            .is_some_and(|g| (g.tex.width, g.tex.height) == fb)
        {
            return Ok(());
        }
        self.generated = None;
        let g = Target::new(&self.gl, fb, TexFormat::Rgba8)?;
        g.fbo.bind_invalidated();
        self.generated_pass(0);
        add(&self.counts.sheets, 1);
        self.generated = Some(g);
        Ok(())
    }

    /// The programs for a curve.
    fn curve(&self, transfer: i32) -> Option<&Curve> {
        usize::try_from(transfer)
            .ok()
            .and_then(|t| self.curves.get(t))
            .and_then(Option::as_ref)
    }

    /// The plain program bound with a draw's uniforms (a frame's curves are there before
    /// it draws: `ensure_curve`).
    fn plain_uniforms(&self, transfer: i32, alpha: f32, fade: (f32, f32)) {
        if let Some(c) = self.curve(transfer) {
            c.plain.program.bind();
            c.plain.set_layer(alpha, fade);
        }
    }

    /// The generated background's texture drawn over the bound target at opacity `o`,
    /// through `transfer`.
    fn draw_generated(&self, transfer: i32, o: f32) {
        if let Some(g) = &self.generated {
            g.tex.bind();
            self.plain_uniforms(transfer, o, (0.0, 0.0));
            self.full.draw();
            add(&self.counts.draws, 1);
        }
    }

    /// The ground's sheets laid into the bound target, sharp: the generated background, the
    /// pictures as they are (each at its opacity), through `transfer`. The first replaces
    /// what the target held. `whole`: all of the target is laid and nothing was drawn into
    /// it yet (no scissor is set), so the generated background, which is opaque black
    /// through every curve (the test below holds it to that), is a clear and not a
    /// full-screen textured draw: a tiler clears its tiles for nothing, and need not load
    /// them. Under a scissor (a capture) it stays a draw: a clear of part of a target is a
    /// quad with the scissor off (`pass`).
    fn lay_sharp(&self, scene: &Scene, ground: &Ground, transfer: i32, whole: bool) {
        for (n, (sheet, o)) in ground.sheets.iter().enumerate() {
            self.gl.blend(n > 0);
            match *sheet {
                Sheet::Generated if whole && n == 0 && *o >= 1.0 => {
                    self.gl.scissor(None);
                    self.gl.clear(BLACK);
                }
                Sheet::Generated => self.draw_generated(transfer, *o),
                Sheet::Picture(i) => {
                    let pic = scene
                        .background
                        .get(i)
                        .and_then(|s| s.pic)
                        .and_then(|p| self.pictures.get(&p.tex));
                    if let (Some(p), Some(&(first, count))) = (pic, self.back_at.get(i)) {
                        p.tex.bind();
                        self.plain_uniforms(transfer, 1.0, (0.0, 0.0));
                        self.shapes.draw_range(first, count);
                        add(&self.counts.draws, 1);
                    }
                }
            }
        }
        self.gl.blend(false);
    }

    /// Sheet `sheet`'s blurred copy for the scene's frost, made unless kept. False when there
    /// is no room for it (every copy in use this frame).
    fn ensure_plate(&mut self, scene: &Scene, sheet: Sheet) -> Result<bool, String> {
        let key = sheet_key(scene, sheet);
        let frame = self.frame_no;
        if let Some(p) = self
            .plates
            .iter_mut()
            .find(|p| p.key == key && p.frost.to_bits() == scene.frost.to_bits())
        {
            p.used = frame;
            return Ok(true);
        }
        let at = if self.plates.len() < PLATES {
            let target = match self.spare_plates.pop() {
                Some(t) => t,
                None => Target::with_levels(&self.gl, part(4), self.format, LEVELS)?,
            };
            self.plates.push(Plate {
                key,
                frost: f32::NAN,
                target,
                used: frame,
            });
            self.plates.len() - 1
        } else {
            // the least recently used, never one this frame uses
            match self
                .plates
                .iter()
                .enumerate()
                .filter(|(_, p)| p.used < frame)
                .min_by_key(|(_, p)| p.used)
                .map(|(i, _)| i)
            {
                Some(i) => i,
                None => return Ok(false),
            }
        };
        if let Sheet::Picture(i) = sheet
            && let Some(s) = scene.background.get(i)
        {
            shape_vertices(&[s.opacity(1.0)], &mut self.scratch);
            self.one.upload(&self.scratch);
        }
        let t = &self.plates[at].target;
        t.fbo.bind_invalidated();
        match sheet {
            Sheet::Generated => self.generated_pass(0),
            Sheet::Picture(i) => {
                self.gl.clear(CLEAR);
                let pic = scene
                    .background
                    .get(i)
                    .and_then(|s| s.pic)
                    .and_then(|p| self.pictures.get(&p.tex));
                if let Some(p) = pic {
                    p.tex.bind();
                    self.plain_uniforms(0, 1.0, (0.0, 0.0));
                    self.gl.blend(true);
                    self.one.draw();
                    self.gl.blend(false);
                    add(&self.counts.draws, 1);
                }
            }
        }
        self.blur_in(t, scene.frost, None);
        t.tex.make_mipmaps();
        add(&self.counts.sheets, 1);
        let p = &mut self.plates[at];
        p.key = key;
        p.frost = scene.frost;
        p.used = frame;
        Ok(true)
    }

    /// Level 0 for the scene's ground (the module's description, step 1).
    fn ensure_zero(&mut self, scene: &Scene, ground: &Ground) -> Result<(), String> {
        self.zero = None;
        if ground.sheets.is_empty() {
            return Ok(());
        }
        let sig = {
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut h = DefaultHasher::new();
            ground.signature(scene).hash(&mut h);
            scene.frost.to_bits().hash(&mut h);
            h.finish()
        };
        if !scene.blur {
            if self.sharp0.as_ref().is_none_or(|(_, s)| *s != sig) {
                let t = match self.sharp0.take() {
                    Some((t, _)) => t,
                    None => Target::new(&self.gl, part(2), TexFormat::Rgba8)?,
                };
                t.fbo.bind_invalidated();
                self.lay_sharp(scene, ground, 0, true);
                add(&self.counts.sheets, 1);
                self.sharp0 = Some((t, sig));
            }
            self.zero = Some(Zero::Sharp);
            return Ok(());
        }
        let sheets: Vec<Sheet> = ground.sheets.iter().map(|s| s.0).collect();
        let mut ready = true;
        for s in &sheets {
            ready &= self.ensure_plate(scene, *s)?;
        }
        // the next backdrop's, ahead of its cross-fade
        for i in &ground.ahead {
            self.ensure_plate(scene, Sheet::Picture(*i))?;
        }
        if !ready {
            return Ok(());
        }
        if let Some(s) = ground.single() {
            self.zero = Some(Zero::Plate(sheet_key(scene, s)));
            return Ok(());
        }
        if self.mixed.as_ref().is_none_or(|(_, s)| *s != sig) {
            let t = match (self.mixed.take(), self.spare_mixed.take()) {
                (Some((t, _)), _) | (None, Some(t)) => t,
                (None, None) => Target::with_levels(&self.gl, part(4), self.format, LEVELS)?,
            };
            t.fbo.bind_invalidated();
            for (n, (sheet, o)) in ground.sheets.iter().enumerate() {
                let key = sheet_key(scene, *sheet);
                let Some(p) = self.plates.iter().find(|p| p.key == key) else {
                    continue;
                };
                self.gl.blend(n > 0);
                p.target.tex.bind();
                self.plain_uniforms(0, *o, (0.0, 0.0));
                self.full.draw();
                add(&self.counts.draws, 1);
            }
            self.gl.blend(false);
            t.tex.make_mipmaps();
            add(&self.counts.sheets, 1);
            self.mixed = Some((t, sig));
        }
        self.zero = Some(Zero::Mixed);
        Ok(())
    }

    /// What glass with only the ground beneath samples (any sheet's copy where none could be
    /// made for this frame).
    fn zero_tex(&self) -> Option<&Texture> {
        let made = match self.zero {
            Some(Zero::Plate(key)) => self
                .plates
                .iter()
                .find(|p| p.key == key)
                .map(|p| &p.target.tex),
            Some(Zero::Mixed) => self.mixed.as_ref().map(|(t, _)| &t.tex),
            Some(Zero::Sharp) => self.sharp0.as_ref().map(|(t, _)| &t.tex),
            None => None,
        };
        made.or_else(|| self.plates.first().map(|p| &p.target.tex))
    }

    /// A group's program bound with a draw's uniforms.
    fn shape_uniforms(
        &self,
        fb: (u32, u32),
        transfer: i32,
        alpha: f32,
        fade: (f32, f32),
        frost: f32,
        group: Option<Group>,
    ) {
        let p = self
            .curve(transfer)
            .zip(group)
            .and_then(|(c, g)| c.groups.get(g.index()));
        if let Some(p) = p {
            p.program.bind();
            p.set_fb(fb);
            p.set_layer(alpha, fade);
            p.set_frost(frost);
        }
    }

    /// The frame's vertices into the two buffers, one upload each: every shape (each
    /// picture over the background, then each draw call's) and every glyph, and where each
    /// draw's are. A draw call a buffer was an upload a draw, 17 to 145 a frame.
    ///
    /// Each buffer is uploaded in whole pages ([`paged`]), the rest of the last one zeros no
    /// draw reads: a buffer given new contents at the size it has is a discard and a write
    /// in the driver, at another size a buffer made anew (Mesa `bufferobj.c`,
    /// `bufferobj_data`), and a frame's vertices seldom cross a page from one frame to the
    /// next. V3D's buffers are whole pages in any case.
    fn upload(&mut self, scene: &Scene, plan: &Plan) {
        self.scratch.clear();
        self.glyph_scratch.clear();
        self.back_at.clear();
        self.draw_at.clear();
        for s in &scene.background {
            let first = self.scratch.len() / SHAPE_FLOATS;
            add_shape_vertices(std::slice::from_ref::<Shape>(s), &mut self.scratch);
            self.back_at
                .push((first, self.scratch.len() / SHAPE_FLOATS - first));
        }
        self.segs.clear();
        for draw in &plan.draws {
            let layer = &scene.layers[draw.layer];
            let from = self.segs.len();
            match draw.what {
                What::Shapes { start, end } => {
                    // a run for each run of one group's kinds: a program a group
                    let mut first = self.scratch.len() / SHAPE_FLOATS;
                    add_shape_vertices(&layer.shapes[start..end], &mut self.scratch);
                    for s in &layer.shapes[start..end] {
                        let group = Some(Group::of(s.kind.code()));
                        match self.segs[from..].last_mut() {
                            Some(seg) if seg.group == group => seg.count += 6,
                            Some(_) | None => self.segs.push(Seg {
                                group,
                                first,
                                count: 6,
                            }),
                        }
                        first += 6;
                    }
                }
                What::Glyphs => {
                    let first = self.glyph_scratch.len() / GLYPH_FLOATS;
                    add_glyph_vertices(
                        &layer.glyphs,
                        (self.atlas.width, self.atlas.height),
                        &mut self.glyph_scratch,
                    );
                    self.segs.push(Seg {
                        group: None,
                        first,
                        count: self.glyph_scratch.len() / GLYPH_FLOATS - first,
                    });
                }
            }
            let first_shape = match draw.what {
                What::Shapes { start, .. } => start,
                What::Glyphs => 0,
            };
            self.draw_at.push((from, self.segs.len(), first_shape));
        }
        if !self.scratch.is_empty() {
            self.scratch.resize(paged(self.scratch.len()), 0.0);
            self.shapes.upload(&self.scratch);
        }
        if !self.glyph_scratch.is_empty() {
            self.glyph_scratch
                .resize(paged(self.glyph_scratch.len()), 0.0);
            self.glyphs.upload(&self.glyph_scratch);
        }
    }

    /// Draw call `d` into the bound target (`fb` its size in pixels), or the part of it
    /// `draw` says (`still::span`: a run of its shapes); `frame`: into the frame itself
    /// (counted), not a capture.
    #[allow(clippy::too_many_arguments)]
    fn draw_one(
        &self,
        d: usize,
        draw: &Draw,
        scene: &Scene,
        fb: (u32, u32),
        transfer: i32,
        frame: bool,
    ) {
        let layer = &scene.layers[draw.layer];
        let fade = layer.fade.unwrap_or((0.0, 0.0));
        let Some((segs, first_shape)) = self
            .draw_at
            .get(d)
            .and_then(|&(from, to, shape)| Some((self.segs.get(from..to)?, shape)))
        else {
            return;
        };
        // the vertices of the shapes `draw` holds, among the call's: six a shape
        let within = |seg: &Seg| -> Option<(usize, usize)> {
            let What::Shapes { start, end } = draw.what else {
                return Some((seg.first, seg.count));
            };
            let base = segs.first().map_or(0, |s| s.first);
            let lo = base + 6 * start.saturating_sub(first_shape);
            let hi = base + 6 * end.saturating_sub(first_shape);
            let (a, b) = (seg.first.max(lo), (seg.first + seg.count).min(hi));
            (a < b).then(|| (a, b - a))
        };
        match draw.what {
            What::Shapes { start, end } if draw.tex != 0 => {
                // a picture: its own texture where the glass's would be, read plainly; square,
                // through the plain program
                let Some(p) = self.pictures.get(&draw.tex) else {
                    return;
                };
                // a picture's shadow reads its own texture, made with the picture
                let shadow = layer.shapes[start..end].iter().any(|s| {
                    s.pic
                        .is_some_and(|q| matches!(q.fit, crate::scene::Fit::Shadow { .. }))
                });
                if shadow {
                    let Some(t) = &p.shadow else {
                        return;
                    };
                    t.bind();
                } else {
                    p.tex.bind();
                }
                let square = layer.shapes[start..end].iter().all(|s| s.radius <= 0.0);
                for seg in segs {
                    let Some((first, count)) = within(seg) else {
                        continue;
                    };
                    if square {
                        self.plain_uniforms(transfer, layer.alpha, fade);
                    } else {
                        self.shape_uniforms(
                            fb,
                            transfer,
                            layer.alpha,
                            fade,
                            scene.frost,
                            seg.group,
                        );
                    }
                    self.shapes.draw_range(first, count);
                }
                if frame {
                    add(&self.counts.shapes, (end - start) as u32);
                }
            }
            What::Shapes { start, end } => {
                let beneath = match draw.level {
                    0 => self.zero_tex(),
                    k => self.levels.get(k - 1).and_then(|l| {
                        if scene.blur {
                            Some(&l.target.tex)
                        } else {
                            l.sharp.as_ref().map(|t| &t.tex)
                        }
                    }),
                };
                if let Some(t) = beneath {
                    t.bind();
                }
                if let Some(s) = &self.trilinear {
                    s.bind(true);
                }
                let base = segs.first().map_or(0, |s| s.first);
                for seg in segs {
                    let Some((first, count)) = within(seg) else {
                        continue;
                    };
                    self.shape_uniforms(fb, transfer, layer.alpha, fade, scene.frost, seg.group);
                    if !frame || seg.group != Some(Group::Glass) || !self.candidate.parts {
                        self.shapes.draw_range(first, count);
                        continue;
                    }
                    // glass into the frame (or its still copy, drawn as the frame is: no
                    // scissor set): a box-like one with a flat inside in parts
                    let mut from = first;
                    for v in (first..first + count).step_by(6) {
                        let shape = layer.shapes.get(first_shape + (v - base) / 6);
                        let Some(px) = shape.and_then(|s| flat_inside(s, fb)) else {
                            continue;
                        };
                        if v > from {
                            self.shapes.draw_range(from, v - from);
                        }
                        self.glass_in_parts(v, px, fb, transfer, layer.alpha, fade, scene.frost);
                        from = v + 6;
                    }
                    if from < first + count {
                        self.shapes.draw_range(from, first + count - from);
                    }
                }
                if let Some(s) = &self.trilinear {
                    s.bind(false);
                }
                if frame {
                    let shapes = &layer.shapes[start..end];
                    add(&self.counts.shapes, shapes.len() as u32);
                    let glass = shapes.iter().filter(|s| s.kind == Kind::Glass).count();
                    add(&self.counts.glass, glass as u32);
                }
            }
            What::Glyphs => {
                self.atlas.bind();
                if let Some(c) = self.curve(transfer) {
                    c.text.program.bind();
                    c.text.set_layer(layer.alpha, fade);
                }
                for seg in segs {
                    self.glyphs.draw_range(seg.first, seg.count);
                }
            }
        }
        // a run is a draw call (of a call drawn in part, those that were drawn)
        let drawn = segs.iter().filter(|s| within(s).is_some()).count();
        add(&self.counts.draws, drawn.max(1) as u32);
    }

    /// The glass shape whose six vertices begin at `v` in the frame's buffer, in two parts
    /// over the frame `fb` big: its rim by the glass's program (bound, with the draw's
    /// uniforms) under four scissors round `px` ([`flat_inside`]), and its flat inside by
    /// the curve's small program under a scissor over `px`. Both draw the whole shape's
    /// vertices, so each pixel's inputs are what the shape drawn whole gives it; the glass's
    /// program is bound again after.
    #[allow(clippy::too_many_arguments)]
    fn glass_in_parts(
        &self,
        v: usize,
        px: [u32; 4],
        fb: (u32, u32),
        transfer: i32,
        alpha: f32,
        fade: (f32, f32),
        frost: f32,
    ) {
        let Some(p) = self.curve(transfer).and_then(|c| c.inside.as_ref()) else {
            // its program not made: the glass whole
            self.shapes.draw_range(v, 6);
            add(&self.counts.draws, 1);
            return;
        };
        for r in once::outside(px, fb) {
            if r.2 > 0 && r.3 > 0 {
                self.gl.scissor(Some(r));
                self.shapes.draw_range(v, 6);
                add(&self.counts.draws, 1);
            }
        }
        p.program.bind();
        p.set_fb(fb);
        p.set_layer(alpha, fade);
        p.set_frost(frost);
        let [x0, y0, x1, y1] = px;
        self.gl.scissor(Some((x0, y0, x1 - x0, y1 - y0)));
        self.shapes.draw_range(v, 6);
        add(&self.counts.draws, 1);
        self.gl.scissor(None);
        self.shape_uniforms(fb, transfer, alpha, fade, frost, Some(Group::Glass));
    }

    /// Capture `k` of `plan` made over `region`: the ground and the draws beneath it drawn
    /// again (in sRGB, as the sheets' copies are kept), filtered and blurred as the frost
    /// says, into its level's target; with the blur off, at half the frame's size as they
    /// are.
    fn capture(&self, k: usize, plan: &Plan, scene: &Scene, ground: &Ground, region: &Rect) {
        let (Some(level), Some(c)) = (self.levels.get(k), plan.captures.get(k)) else {
            return;
        };
        self.capture_into(
            &level.target,
            level.sharp.as_ref(),
            c.draws,
            plan,
            scene,
            ground,
            region,
        );
    }

    /// The ground and the frame's first `draws` draw calls drawn again over `region` and
    /// blurred into `target` ([`Self::capture`]; `kept_sharp`: where they go with the blur
    /// off).
    #[allow(clippy::too_many_arguments)]
    fn capture_into(
        &self,
        target: &Target,
        kept_sharp: Option<&Target>,
        draws: usize,
        plan: &Plan,
        scene: &Scene,
        ground: &Ground,
        region: &Rect,
    ) {
        let Some(half) = self.half.as_ref() else {
            return;
        };
        let sharp = scene.frost <= SHARP_FROST;
        let base = match (scene.blur, kept_sharp) {
            (false, Some(t)) => t,
            (false, None) => return,
            (true, _) if sharp => half,
            (true, _) => target,
        };
        add(&self.counts.captures, 1);
        let size = (base.tex.width, base.tex.height);
        // bound as it is, never invalidated: it is drawn into under a scissor, and what it
        // holds outside the region is read again (the blur's taps at the region's edge, and
        // the levels of detail, which are made from the whole target and which the glass's
        // rim reads), so that has to stay what it was: black from when the target was made,
        // then what earlier captures drew. Invalidated, it would be the driver's to leave or
        // to lose. A tiler loads the tiles under the region for it, as it does for the
        // blur's passes into these targets already; no pass more (on the Pi 5 the load costs
        // nothing that shows: 7.39 ms a frame either way, 2026-12-20).
        base.fbo.bind();
        self.gl.scissor(Some(region.pixels(size)));
        self.lay_sharp(scene, ground, 0, false);
        self.gl.blend(true);
        for (d, draw) in plan.draws.iter().enumerate().take(draws) {
            self.draw_one(d, draw, scene, size, 0, false);
        }
        self.gl.blend(false);
        if !scene.blur {
            self.gl.scissor(None);
            return;
        }
        if sharp {
            self.pass(&self.down, &half.tex, target, 1.0, 1.0, Some(region));
        }
        self.blur_in(target, scene.frost, Some(region));
        self.gl.scissor(None);
        target.tex.make_mipmaps();
    }

    /// The frame's captures made where what they hold changed (`levels::fresh`): their
    /// signatures. `marks`: the capture a turn's pane samples is laid from the two blurred
    /// pictures instead ([`Self::lay_turn`]).
    fn captures(
        &mut self,
        scene: &Scene,
        plan: &Plan,
        ground: &Ground,
        marks: Option<&Marks>,
    ) -> Vec<u64> {
        let mut sigs: Vec<u64> = Vec::with_capacity(plan.captures.len());
        for k in 0..plan.captures.len() {
            if let Some(m) = marks.filter(|m| m.level == k + 1) {
                self.lay_turn(k, m);
                // what it holds is no capture of a frame: made again by the next frame
                // that needs one
                self.levels[k].kept = None;
                let mut h = std::hash::DefaultHasher::new();
                std::hash::Hash::hash(
                    &(
                        [m.s, m.dim, m.page, m.over].map(f32::to_bits),
                        self.turn_held(),
                    ),
                    &mut h,
                );
                sigs.push(std::hash::Hasher::finish(&h));
                continue;
            }
            match levels::fresh(self.levels[k].kept, scene, plan, k, &sigs) {
                Fresh::Keep(sig) => sigs.push(sig),
                Fresh::Capture(c) => {
                    self.capture(k, plan, scene, ground, &c.region);
                    self.levels[k].kept = Some(c);
                    sigs.push(c.sig);
                }
            }
        }
        sigs
    }

    /// What the turn's blurred pictures hold, by `once::Picture::index`.
    fn turn_held(&self) -> [Option<Sig>; 4] {
        self.once.as_ref().map_or([None; 4], |o| {
            o.held
                .each_ref()
                .map(|h| h.as_ref().and_then(|(_, sig)| *sig))
        })
    }

    /// At a rest: the blurred pictures that a turn from `scene` would not mix let go, all of
    /// them where no turn can begin from it (two quarter-size pictures with their levels,
    /// 2.8 MB; four for the candidate `once-wizard`); made again at the rest before the next
    /// turn.
    fn let_go_of_turn(&mut self, scene: &Scene) {
        if self.once.is_none() {
            return;
        }
        let mut wanted = [false; 4];
        if let Some(turn) = scene.turn.as_deref() {
            for (p, _) in self.turn_wants(scene, turn) {
                wanted[p.index()] = true;
            }
        }
        if !wanted.contains(&true) {
            // its mesh too
            self.once = None;
            return;
        }
        if let Some(o) = self.once.as_mut() {
            for (held, wanted) in o.held.iter_mut().zip(wanted) {
                if !wanted {
                    *held = None;
                }
            }
        }
    }

    /// Whether the ground beneath `scene` is the generated background alone, black.
    fn black_ground(&self, scene: &Scene) -> bool {
        let g = ground::ground(scene, |t| self.pictures.get(&t).is_some_and(|p| p.opaque));
        matches!(g.sheets.as_slice(), [(Sheet::Generated, o)] if *o >= 1.0)
    }

    /// The pictures `turn` mixes (but the ground's where it is black: it adds nothing) and
    /// what each is to hold.
    fn turn_wants(&self, scene: &Scene, turn: &Turn) -> Vec<(Beneath, Sig)> {
        let sigs = once::sigs(scene, turn);
        let black = self.black_ground(scene);
        once::pictures(turn)
            .iter()
            .copied()
            .filter(|p| !(black && *p == Beneath::Ground))
            .map(|p| (p, sigs[p.index()]))
            .collect()
    }

    /// The turn `scene` says that is drawn from blurred pictures made ahead (`crate::once`):
    /// Settings' own; the setup wizard's (what is over the page fades in those) only for the
    /// candidate `once-wizard`.
    fn turn_of<'a>(&self, scene: &'a Scene) -> Option<&'a Turn> {
        let turn = scene.turn.as_deref()?;
        (!turn.over_fades || self.candidate.once_wizard).then_some(turn)
    }

    /// The marks of a frame of a pane's turn that is drawn from blurred pictures made ahead
    /// (`crate::once`); none: the frame is drawn as it is.
    fn turning(&self, scene: &Scene, plan: &Plan, transfer: usize) -> Option<Marks> {
        let turn = self.turn_of(scene)?;
        let now = turn.now?;
        // what the frame asks of them: all but the bars, which move as it turns (`Sig`)
        let held = self.turn_held();
        let wants = self.turn_wants(scene, turn);
        if wants
            .iter()
            .any(|(p, sig)| held[p.index()].map(|h| h.turn) != Some(sig.turn))
        {
            return None;
        }
        // the flat inside's program, which the driver may have refused
        self.curves.get(transfer)?.as_ref()?.inside.as_ref()?;
        self.generated.as_ref()?;
        let black = !wants.iter().any(|(p, _)| *p == Beneath::Ground);
        once::marks(scene, plan, now)
            .filter(|m| m.level <= self.levels.len())
            .map(|m| Marks {
                fades: turn.over_fades,
                black,
                ..m
            })
    }

    /// What the pane's glass samples in a frame of its turn, into capture `k`'s target: the
    /// pictures each at its share, darkened as the scrim darkens. Settings' own turn: the
    /// one without the page and the one with it (the page shows at `1 - s`); the wizard's:
    /// four (`once::Picture::share`). A pass at a quarter of the frame's size.
    fn lay_turn(&self, k: usize, m: &Marks) {
        let (Some(o), Some(level)) = (self.once.as_ref(), self.levels.get(k)) else {
            return;
        };
        let tex = |p: Beneath| o.held[p.index()].as_ref().map(|(t, _)| &t.tex);
        level.target.fbo.bind();
        self.gl.scissor(None);
        self.gl.blend(false);
        if !m.fades {
            if let (Some(without), Some(with)) = (tex(Beneath::Over), tex(Beneath::Both)) {
                without.bind();
                self.plain_uniforms(0, 1.0, (0.0, 0.0));
                self.full.draw();
                // the one with the page added at its share, to the other's share of what
                // is there
                self.gl.blend_under(m.dim * m.s);
                with.bind();
                self.plain_uniforms(0, m.dim * (1.0 - m.s), (0.0, 0.0));
                self.full.draw();
                add(&self.counts.draws, 2);
            }
        } else {
            // the first laid as it is at its share, each after it added at its own
            let mut first = true;
            for p in Beneath::ALL {
                if m.black && p == Beneath::Ground {
                    continue;
                }
                let Some(t) = tex(p) else {
                    continue;
                };
                if !first {
                    self.gl.blend_under(1.0);
                }
                first = false;
                t.bind();
                self.plain_uniforms(0, m.dim * p.share(m.page, m.over), (0.0, 0.0));
                self.full.draw();
                add(&self.counts.draws, 1);
            }
        }
        self.gl.blend(false);
        level.target.tex.make_mipmaps();
        add(&self.counts.passes, 1);
    }

    /// A frame of a pane's turn drawn into `target` (`crate::once`): as the frame is, but
    /// the scrim and the pane's shadow round the glass's flat inside only, and the pane's
    /// glass in parts, its flat inside letting what is beneath through as those two would
    /// have left it.
    #[allow(clippy::too_many_arguments)]
    fn draw_turn(
        &mut self,
        target: &Framebuffer,
        scene: &Scene,
        plan: &Plan,
        ground: &Ground,
        fb: (u32, u32),
        transfer: i32,
        m: &Marks,
    ) {
        let layer = &scene.layers[plan.draws[m.glass].layer];
        let glass = &layer.shapes[m.shape];
        let scrim = &scene.layers[m.scrim_layer];
        // the flat inside on whole pixels of the target: what is drawn over it and round
        // it meets on a pixel's edge
        let (inside, px) = once::snapped(once::parts(glass, m.inset).1, fb);
        if let (Some(o), Some(fill)) = (self.once.as_mut(), scrim.shapes.first()) {
            o.scratch.clear();
            for r in once::round(glass, inside) {
                add_shape_part(glass, r, &mut o.scratch);
            }
            add_shape_part(glass, inside, &mut o.scratch);
            for r in once::round(fill, inside) {
                add_shape_part(fill, r, &mut o.scratch);
            }
            o.mesh.upload(&o.scratch);
        }
        let Some(o) = self.once.as_ref() else {
            return;
        };
        self.begin_frame(target, scene, ground, transfer);
        self.gl.blend(true);
        for (d, draw) in plan.draws.iter().enumerate() {
            if d == m.scrim {
                // black through the plain program: the generated background is black
                if let Some(g) = &self.generated {
                    g.tex.bind();
                    self.plain_uniforms(transfer, scrim.alpha, (0.0, 0.0));
                    o.mesh.draw_range(30, 24);
                    add(&self.counts.draws, 1);
                    add(&self.counts.shapes, 1);
                }
                continue;
            }
            if d != m.glass {
                self.draw_one(d, draw, scene, fb, transfer, true);
                continue;
            }
            let What::Shapes { start, end } = draw.what else {
                continue;
            };
            let part = |start, end| Draw {
                what: What::Shapes { start, end },
                ..*draw
            };
            let fade = layer.fade.unwrap_or((0.0, 0.0));
            if m.folded && start < m.shape {
                // the shadows before the glass, round its flat inside: as they are, cut
                // by a scissor
                for (n, r) in once::outside(px, fb).into_iter().enumerate() {
                    self.gl.scissor(Some(r));
                    self.draw_one(d, &part(start, m.shape), scene, fb, transfer, n == 0);
                }
                self.gl.scissor(None);
            } else if start < m.shape {
                self.draw_one(d, &part(start, m.shape), scene, fb, transfer, true);
            }
            if let Some(l) = self.levels.get(m.level - 1) {
                l.target.tex.bind();
            }
            if let Some(s) = &self.trilinear {
                s.bind(true);
            }
            self.shape_uniforms(
                fb,
                transfer,
                layer.alpha,
                fade,
                scene.frost,
                Some(Group::Glass),
            );
            o.mesh.draw_range(0, 24);
            if let Some(p) = self.curve(transfer).and_then(|c| c.inside.as_ref()) {
                self.gl.blend_under(m.under);
                p.program.bind();
                p.set_fb(fb);
                p.set_layer(layer.alpha, fade);
                p.set_frost(scene.frost);
                o.mesh.draw_range(24, 6);
                self.gl.blend(true);
            }
            if let Some(s) = &self.trilinear {
                s.bind(false);
            }
            add(&self.counts.draws, 2);
            add(&self.counts.shapes, 1);
            add(&self.counts.glass, 1);
            if m.shape + 1 < end {
                self.draw_one(d, &part(m.shape + 1, end), scene, fb, transfer, true);
            }
        }
        self.gl.blend(false);
        self.turned += 1;
    }

    /// Ahead of a pane's turn (`crate::once`), with nothing moving: one thing made ready a
    /// call, the picture of what lies beneath the pane without the page, then the one with it
    /// (the glass's flat inside has its program with the curve's). `scene`: the frame that
    /// shows, its turn in it. Whether more remains.
    fn prepare_turn(&mut self, scene: &Scene) -> Result<bool, String> {
        if !scene.blur || scene.backdrop != Backdrop::Background {
            return Ok(false);
        }
        let scene = &*self.seen(scene);
        let Some(turn) = self.turn_of(scene) else {
            return Ok(false);
        };
        if self.last_fb.is_none() || self.half.is_none() {
            return Ok(false);
        }
        if self.once.is_none() {
            self.once = Some(Once {
                held: [None, None, None, None],
                mesh: Mesh::new(&self.gl, &SHAPE_ATTRIBUTES),
                scratch: Vec::new(),
            });
        }
        let held = self.turn_held();
        // in their order: without the page first (`once::pictures`)
        let next = self
            .turn_wants(scene, turn)
            .into_iter()
            .find(|(p, sig)| held[p.index()] != Some(*sig));
        if let Some((picture, sig)) = next {
            if let Some(o) = self.once.as_mut()
                && o.held[picture.index()].is_none()
            {
                let t =
                    Target::with_levels(&self.gl, part(4), self.format, LEVELS)?.cleared(&self.gl);
                o.held[picture.index()] = Some((t, None));
            }
            let (page, over) = picture.holds();
            let under = once::beneath(scene, turn, page, over);
            let mut plan = levels::plan(&under);
            plan.truncate(self.levels.len());
            self.upload(&under, &plan);
            let ground =
                ground::ground(&under, |t| self.pictures.get(&t).is_some_and(|p| p.opaque));
            self.ensure_zero(&under, &ground)?;
            self.captures(&under, &plan, &ground, None);
            let region = once::region(scene, turn);
            if let Some((t, _)) = self
                .once
                .as_ref()
                .and_then(|o| o.held[picture.index()].as_ref())
            {
                self.capture_into(t, None, plan.draws.len(), &plan, &under, &ground, &region);
            }
            if let Some((_, held)) = self
                .once
                .as_mut()
                .and_then(|o| o.held[picture.index()].as_mut())
            {
                *held = Some(sig);
            }
            self.gl.flush();
            let _ = self.take_stats();
            return Ok(true);
        }
        // the captures of the frame that shows, where making the two pictures took their
        // place: made again now, not in the next move's first frame
        let mut plan = levels::plan(scene);
        plan.truncate(self.levels.len());
        let mut sigs: Vec<u64> = Vec::with_capacity(plan.captures.len());
        let mut stale = false;
        for (k, level) in self.levels.iter().enumerate().take(plan.captures.len()) {
            match levels::fresh(level.kept, scene, &plan, k, &sigs) {
                Fresh::Keep(sig) => sigs.push(sig),
                Fresh::Capture(_) => {
                    stale = true;
                    break;
                }
            }
        }
        if stale {
            self.upload(scene, &plan);
            let ground = ground::ground(scene, |t| self.pictures.get(&t).is_some_and(|p| p.opaque));
            self.ensure_zero(scene, &ground)?;
            self.captures(scene, &plan, &ground, None);
            self.gl.flush();
            let _ = self.take_stats();
        }
        Ok(false)
    }

    /// A timer query begun, where there is one to be had.
    fn begin_query(&mut self) -> Option<Query> {
        let q = match self.free_queries.pop() {
            Some(q) => q,
            None => Query::new(&self.gl)?,
        };
        q.begin();
        Some(q)
    }

    /// The scene into `target`; with `by_pass`, each of its three passes timed (the
    /// queries, in order, as many as there were to be had).
    fn draw(
        &mut self,
        target: &Framebuffer,
        scene: &Scene,
        by_pass: bool,
    ) -> Result<Vec<Query>, String> {
        let scene = &*self.seen(scene);
        self.frame_no += 1;
        let mut timed = Vec::new();
        let mut plan = levels::plan(scene);
        plan.truncate(self.levels.len());
        let fb = (target.width, target.height);
        // the frame's curve; sRGB's (the captures') came with the renderer
        self.ensure_curve(match scene.transfer {
            Transfer::Sdr => 0,
            Transfer::Pq => 1,
            Transfer::Hlg => 2,
        })?;
        let q = if by_pass { self.begin_query() } else { None };
        self.upload(scene, &plan);
        let ground = ground::ground(scene, |t| self.pictures.get(&t).is_some_and(|p| p.opaque));
        if ground.sheets.iter().any(|s| s.0 == Sheet::Generated) {
            self.ensure_generated(fb)?;
        }
        self.ensure_zero(scene, &ground)?;
        if let Some(q) = q {
            q.end();
            timed.push(q);
        }
        let q = if by_pass { self.begin_query() } else { None };
        if !scene.blur && !plan.captures.is_empty() {
            // with the blur off: every capture's sharp target at the first frame that has
            // one, none in a later move (with the blur on they are never made)
            for l in &mut self.levels {
                if l.sharp.is_none() {
                    l.sharp =
                        Some(Target::new(&self.gl, part(2), TexFormat::Rgba8)?.cleared(&self.gl));
                }
            }
        }
        let transfer = match scene.transfer {
            Transfer::Sdr => 0,
            Transfer::Pq => 1,
            Transfer::Hlg => 2,
        };
        let marks = self.turning(scene, &plan, usize::try_from(transfer).unwrap_or(0));
        let sigs = self.captures(scene, &plan, &ground, marks.as_ref());
        if let Some(q) = q {
            q.end();
            timed.push(q);
        }
        let q = if by_pass { self.begin_query() } else { None };
        if let Some(m) = marks {
            // a frame of a pane's turn: no still part (all of it changes from frame to frame)
            self.last_running.clear();
            self.last_fb = Some(fb);
            self.draw_turn(target, scene, &plan, &ground, fb, transfer, &m);
            if let Some(q) = q {
                q.end();
                timed.push(q);
            }
            return Ok(timed);
        }
        // the still part: laid from its copy where one holds it, copied where it is worth it
        let now = still::running(scene, &plan, &sigs, fb);
        let steps = still::steps(&plan);
        let sizes = still::sizes(scene, &plan);
        let kept = self.still.as_ref().map(|s| s.1);
        let mut from = 0;
        match still::choose(kept, &self.last_running, &now, |n| sizes.cost(n)) {
            Use::Draw => {}
            Use::Lay(n) => from = n,
            Use::Make(n) => {
                let part = still::span(&plan, &steps, 0, n);
                if self.make_still(scene, &part, &ground, fb, transfer, n, now[n - 1]) {
                    from = n;
                }
            }
        }
        self.last_running = now;
        self.last_fb = Some(fb);
        match (from, self.still.as_ref()) {
            (1.., Some((copy, _))) => {
                target.bind_invalidated();
                copy.tex.bind();
                self.plain_uniforms(0, 1.0, (0.0, 0.0));
                self.full.draw();
                add(&self.counts.draws, 1);
                add(&self.counts.kept, from as u32);
            }
            _ => {
                from = 0;
                self.begin_frame(target, scene, &ground, transfer);
            }
        }
        self.gl.blend(true);
        for (d, draw) in &still::span(&plan, &steps, from, steps.len()) {
            self.draw_one(*d, draw, scene, fb, transfer, true);
        }
        self.gl.blend(false);
        if let Some(q) = q {
            q.end();
            timed.push(q);
        }
        Ok(timed)
    }

    /// With nothing moving, `scene` being what the last frame drew: its still part copied
    /// now where that is worth it (`still::settle`), so that the next move's first frame
    /// lays the copy and no frame of a move draws the whole scene and the copy as well.
    /// Nothing where the scene is not the last frame's (a capture would have to be made,
    /// or a step differs). The GPU's work for it is one pass, between frames.
    fn settle(&mut self, scene: &Scene) -> Result<(), String> {
        self.let_go_of_turn(scene);
        let Some(fb) = self.last_fb else {
            return Ok(());
        };
        let scene = &*self.seen(scene);
        let mut plan = levels::plan(scene);
        plan.truncate(self.levels.len());
        let mut sigs: Vec<u64> = Vec::with_capacity(plan.captures.len());
        for (k, level) in self.levels.iter().enumerate().take(plan.captures.len()) {
            match levels::fresh(level.kept, scene, &plan, k, &sigs) {
                Fresh::Keep(sig) => sigs.push(sig),
                Fresh::Capture(_) => return Ok(()),
            }
        }
        let now = still::running(scene, &plan, &sigs, fb);
        if now != self.last_running {
            return Ok(());
        }
        let kept = self.still.as_ref().map(|s| s.1);
        let sizes = still::sizes(scene, &plan);
        let Some(n) = still::settle(kept, &now, sizes.big, |n| sizes.cost(n)) else {
            return Ok(());
        };
        let transfer = match scene.transfer {
            Transfer::Sdr => 0,
            Transfer::Pq => 1,
            Transfer::Hlg => 2,
        };
        self.ensure_curve(usize::try_from(transfer).unwrap_or(0))?;
        self.upload(scene, &plan);
        let ground = ground::ground(scene, |t| self.pictures.get(&t).is_some_and(|p| p.opaque));
        let part = still::span(&plan, &still::steps(&plan), 0, n);
        self.make_still(scene, &part, &ground, fb, transfer, n, now[n - 1]);
        // sent now: the next frame's work is not queued behind it later
        self.gl.flush();
        // its draws are no frame's
        let _ = self.take_stats();
        Ok(())
    }

    /// `target` bound and begun: the ground laid (or transparent while a file plays).
    fn begin_frame(&self, target: &Framebuffer, scene: &Scene, ground: &Ground, transfer: i32) {
        match scene.backdrop {
            Backdrop::Background => {
                target.bind_invalidated();
                self.lay_sharp(scene, ground, transfer, true);
            }
            Backdrop::Clear => {
                target.bind();
                self.gl.clear(CLEAR);
            }
        }
    }

    /// The frame's first `n` steps copied (`crate::still`; `part` the draw calls they are):
    /// the ground and they drawn into a target of the frame's size, as into the frame. False
    /// where the target couldn't be made (the frame is then drawn whole).
    #[allow(clippy::too_many_arguments)]
    fn make_still(
        &mut self,
        scene: &Scene,
        part: &[(usize, Draw)],
        ground: &Ground,
        fb: (u32, u32),
        transfer: i32,
        n: usize,
        sig: u64,
    ) -> bool {
        let fits = self
            .still
            .as_ref()
            .is_some_and(|(t, _)| (t.tex.width, t.tex.height) == fb);
        if !fits {
            // the frame's own format: the lent buffers are 8 bits a channel; the one made
            // with the buffers where it is their size
            self.still = None;
            let spare = self
                .spare_still
                .take()
                .filter(|t| (t.tex.width, t.tex.height) == fb);
            let made = match spare {
                Some(t) => Ok(t),
                None => Target::new(&self.gl, fb, TexFormat::Rgba8),
            };
            match made {
                Ok(t) => {
                    self.still = Some((t, Still { steps: 0, sig: 0 }));
                }
                Err(_) => return false,
            }
        }
        let Some((copy, _)) = self.still.take() else {
            return false;
        };
        self.begin_frame(&copy.fbo, scene, ground, transfer);
        self.gl.blend(true);
        for (d, draw) in part {
            self.draw_one(*d, draw, scene, fb, transfer, true);
        }
        self.gl.blend(false);
        self.still = Some((copy, Still { steps: n, sig }));
        true
    }

    /// The counts of the frame just drawn, and the bytes of the renderer's own textures.
    fn take_stats(&self) -> FrameStats {
        let c = &self.counts;
        FrameStats {
            draw_calls: c.draws.take(),
            shapes: c.shapes.take(),
            glass: c.glass.take(),
            captures: c.captures.take(),
            blur_passes: c.passes.take(),
            sheets: c.sheets.take(),
            kept: c.kept.take(),
            target_bytes: self.target_bytes(),
        }
    }

    fn target_bytes(&self) -> u64 {
        let one = |t: Option<&Target>| t.map_or(0, |t| t.bytes);
        one(self.generated.as_ref())
            + self
                .blur
                .as_ref()
                .map_or(0, |b| b.eighth.bytes + b.sixteenth.bytes)
            + self.plates.iter().map(|p| p.target.bytes).sum::<u64>()
            + self.spare_plates.iter().map(|t| t.bytes).sum::<u64>()
            + one(self.spare_mixed.as_ref())
            + one(self.spare_still.as_ref())
            + one(self.mixed.as_ref().map(|m| &m.0))
            + one(self.sharp0.as_ref().map(|m| &m.0))
            + one(self.half.as_ref())
            + one(self.still.as_ref().map(|s| &s.0))
            + self
                .once
                .as_ref()
                .map_or(0, |o| o.held.iter().flatten().map(|(t, _)| t.bytes).sum())
            + self
                .levels
                .iter()
                .map(|l| l.target.bytes + one(l.sharp.as_ref()))
                .sum::<u64>()
    }

    /// The bytes of the renderer's own targets now, the ones made ahead included (the
    /// tests').
    #[cfg(test)]
    pub(crate) fn held_bytes(&self) -> u64 {
        self.target_bytes()
    }

    /// The copy of the still part forgotten: the next frames draw whole (the tests').
    #[cfg(test)]
    pub fn forget_still(&mut self) {
        self.still = None;
        self.last_running.clear();
    }

    /// The draw calls the last frame laid from its copy (the tests').
    #[cfg(test)]
    pub fn last_kept(&self) -> u32 {
        self.offscreen_stats.kept
    }

    /// The generated background's texture drawn through `transfer` into a target of `size`
    /// and read back (RGBA8): what `lay_sharp` replaces by a clear.
    #[cfg(test)]
    pub(crate) fn generated_drawn(
        &mut self,
        transfer: Transfer,
        size: (u32, u32),
    ) -> Result<Vec<u8>, String> {
        self.ensure_generated(size)?;
        let target = Target::new(&self.gl, size, TexFormat::Rgba8)?;
        target.fbo.bind_invalidated();
        self.gl.blend(false);
        let transfer = match transfer {
            Transfer::Sdr => 0,
            Transfer::Pq => 1,
            Transfer::Hlg => 2,
        };
        self.draw_generated(transfer, 1.0);
        let read = Readback::load(self.display.egl(), &self.gl)?;
        read.rgba(size.0, size.1)
    }

    /// Draws with these candidates from here on (the audit's and the tests').
    #[cfg(test)]
    pub(crate) fn set_candidate(&mut self, c: Candidate) {
        self.candidate = c;
    }

    /// How many frames were drawn from a turn's two blurred pictures (the tests').
    #[cfg(test)]
    pub(crate) fn turned(&self) -> u32 {
        self.turned
    }

    /// Waits until the GPU has drawn the still part's copy (a pixel of it read back): the
    /// audit's, so that a copy made at rest is in no measured frame's time. The program
    /// never waits for it.
    #[cfg(test)]
    pub(crate) fn wait_for_the_copy(&self) -> Result<(), String> {
        let Some((copy, _)) = &self.still else {
            return Ok(());
        };
        copy.fbo.bind();
        let read = Readback::load(self.display.egl(), &self.gl)?;
        read.rgba(1, 1).map(|_| ())
    }

    /// Waits until the GPU has made what a pane's turn is drawn from (`crate::once`; a pixel
    /// of each picture read back): the audit's, so that what is made at rest is in no
    /// measured frame's time. The program never waits for it.
    #[cfg(test)]
    pub(crate) fn wait_for_the_turn(&self) -> Result<(), String> {
        let Some(o) = &self.once else {
            return Ok(());
        };
        for (t, _) in o.held.iter().flatten() {
            t.fbo.bind();
            let read = Readback::load(self.display.egl(), &self.gl)?;
            read.rgba(1, 1)?;
        }
        Ok(())
    }

    /// The scene as it is drawn: a backdrop its background holds twice in a row held once
    /// (`ground::merged`); none: as it is. A frame's comes held once already
    /// (`Painter::render`, which needs no copy); the rest's, a turn's ahead and the
    /// audit's are made here.
    fn seen<'a>(&self, scene: &'a Scene) -> std::borrow::Cow<'a, Scene> {
        let opaque = |t| self.pictures.get(&t).is_some_and(|p| p.opaque);
        match ground::merged(&scene.background, opaque) {
            Some(b) => std::borrow::Cow::Owned(ground::with_background(scene, b)),
            None => std::borrow::Cow::Borrowed(scene),
        }
    }

    /// The scene drawn into a texture of its own and read back: RGBA8, rows top first. For
    /// the build machine's screenshot.
    pub fn offscreen(&mut self, scene: &Scene, size: (u32, u32)) -> Result<Vec<u8>, String> {
        let target = Target::new(&self.gl, size, TexFormat::Rgba8)?;
        self.draw(&target.fbo, scene, false)?;
        self.offscreen_stats = self.take_stats();
        target.fbo.bind();
        let read = Readback::load(self.display.egl(), &self.gl)?;
        let px = read.rgba(size.0, size.1)?;
        match self.gl.take_error() {
            None => Ok(px),
            Some(e) => Err(format!("GL error {e:#06x} drawing the frame")),
        }
    }

    /// Each of `scenes` drawn in turn into a texture of `size`, timed by pass and counted as
    /// on the box, and read back at the end (which waits for the GPU): each frame's GPU time
    /// and counts. For the build machine's measurements; `crate::shot` does not call it yet.
    #[allow(dead_code)]
    pub fn measure(
        &mut self,
        scenes: &[Scene],
        size: (u32, u32),
    ) -> Result<Vec<(GpuTime, FrameStats, f64)>, String> {
        // one target for every measured frame: making a frame-sized one is no part of a
        // frame on the box, where the buffers are lent
        let target = match self.measured.take() {
            Some(t) if (t.tex.width, t.tex.height) == size => t,
            _ => Target::new(&self.gl, size, TexFormat::Rgba8)?,
        };
        let mut out = Vec::new();
        let mut timings = Vec::new();
        for scene in scenes {
            let t0 = Instant::now();
            let timed = self.draw(&target.fbo, scene, true)?;
            let cpu = t0.elapsed().as_secs_f64() * 1000.0;
            out.push((GpuTime::default(), self.take_stats(), cpu));
            timings.push(timed);
        }
        target.fbo.bind();
        let read = Readback::load(self.display.egl(), &self.gl)?;
        read.rgba(1, 1)?;
        // the build machine's tool only: waits for the GPU's times, a second at most
        for _ in 0..200 {
            if timings.iter().flatten().all(|q| q.result_ns().is_some()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        for (o, qs) in out.iter_mut().zip(timings) {
            let ms: Vec<f64> = qs
                .iter()
                .map(|q| q.result_ns().map_or(f64::NAN, |ns| ns as f64 / 1e6))
                .collect();
            if let [g, c, f] = ms[..] {
                o.0 = GpuTime {
                    total: g + c + f,
                    cpu: o.2,
                    passes: Some(Passes {
                        ground: g,
                        captures: c,
                        frame: f,
                    }),
                };
            }
            self.free_queries.extend(qs);
        }
        self.measured = Some(target);
        Ok(out)
    }
}

impl Renderer {
    /// `Painter::render`'s frame, the scene as it is drawn.
    fn render_seen(&mut self, buffer: BufferId, scene: &Scene) -> Result<Rendered, String> {
        let t0 = Instant::now();
        self.gl.take_error();
        let Some(index) = self.slots.iter().position(|s| s.id == buffer) else {
            return Err("the buffer isn't imported".to_string());
        };
        // timed only while few frames wait for their times
        let timed = self.pending.len() < QUERIES;
        let by_pass = timed && self.by_pass;
        let whole = if timed && !by_pass {
            self.begin_query()
        } else {
            None
        };
        // the slot is taken out while it is drawn into, and put back
        let slot = self.slots.swap_remove(index);
        let drawn = self.draw(&slot.fbo, scene, by_pass);
        self.slots.push(slot);
        let inside = t0.elapsed().as_secs_f64() * 1000.0;
        if let Some(q) = whole {
            q.end();
            self.pending.push_back(Timing::Total(q, inside));
        }
        let mut qs = drawn?;
        if qs.len() == 3 {
            let mut it = qs.drain(..);
            if let (Some(a), Some(b), Some(c)) = (it.next(), it.next(), it.next()) {
                self.pending.push_back(Timing::Passes([a, b, c], inside));
            }
        }
        self.free_queries.append(&mut qs);
        let stats = self.take_stats();
        let fence = self.display.fence(&self.gl)?;
        Ok(Rendered {
            fence: Some(fence),
            cpu_ms: t0.elapsed().as_secs_f64() * 1000.0,
            gl_error: self.gl.take_error(),
            stats,
        })
    }
}

impl Painter for Renderer {
    fn can_draw(&self) -> bool {
        true
    }

    fn at_rest(&mut self, scene: &Scene) -> Result<(), String> {
        self.settle(scene)
    }

    fn warm_more(&mut self) -> bool {
        let Some(t) = self.curve_to_make() else {
            return false;
        };
        // one that can't be made is said and not tried again; the next curve's are made
        // all the same
        let _ = self.make_next(t);
        self.curve_to_make().is_some()
    }

    fn take_lines(&mut self) -> Vec<String> {
        std::mem::take(&mut self.said)
    }

    fn turn_ahead(&mut self, scene: &Scene) -> Result<bool, String> {
        self.prepare_turn(scene)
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
        let size = set.buffers.first().map(|b| (b.info.width, b.info.height));
        drop(set);
        if let Some(fb) = size {
            self.make_frame_spares(fb);
        }
        Ok(())
    }

    fn drop_set(&mut self) {
        self.slots.clear();
    }

    fn render(&mut self, buffer: BufferId, scene: &mut Scene) -> Result<Rendered, String> {
        // a backdrop its background holds twice in a row held once while it is drawn
        // (`ground::merged`): only the background made anew, and the scene's own put back
        let opaque = |t| self.pictures.get(&t).is_some_and(|p| p.opaque);
        let own = ground::merged(&scene.background, opaque)
            .map(|b| std::mem::replace(&mut scene.background, b));
        let rendered = self.render_seen(buffer, scene);
        if let Some(own) = own {
            scene.background = own;
        }
        rendered
    }

    fn gpu_times(&mut self) -> Vec<GpuTime> {
        let mut out = Vec::new();
        loop {
            let ready = match self.pending.front() {
                Some(Timing::Total(q, cpu)) => q.result_ns().map(|ns| GpuTime {
                    total: ns as f64 / 1e6,
                    cpu: *cpu,
                    passes: None,
                }),
                Some(Timing::Passes([a, b, c], cpu)) => {
                    match (a.result_ns(), b.result_ns(), c.result_ns()) {
                        (Some(a), Some(b), Some(c)) => {
                            let p = Passes {
                                ground: a as f64 / 1e6,
                                captures: b as f64 / 1e6,
                                frame: c as f64 / 1e6,
                            };
                            Some(GpuTime {
                                total: p.ground + p.captures + p.frame,
                                cpu: *cpu,
                                passes: Some(p),
                            })
                        }
                        _ => None,
                    }
                }
                None => None,
            };
            let Some(t) = ready else {
                break;
            };
            match self.pending.pop_front() {
                Some(Timing::Total(q, _)) => self.free_queries.push(q),
                Some(Timing::Passes(qs, _)) => self.free_queries.extend(qs),
                None => {}
            }
            out.push(t);
        }
        // the GPU's timer was disturbed (EXT_disjoint_timer_query): not to be trusted
        if self.gl.timer_disjoint() {
            out.clear();
        }
        out
    }

    fn time_passes(&mut self, on: bool) {
        self.by_pass = on;
    }

    fn upload(&mut self, tex: u32, image: &Image, prepared: &Prepared) -> Result<(), String> {
        self.gl.take_error();
        // the picture and its shadow together: a logo never shows without it
        let t = Texture::with_pixels(&self.gl, (image.width, image.height), &image.rgba)?;
        let shadow = match &prepared.shadow {
            Some(sh) => Some(Texture::with_pixels(
                &self.gl,
                (sh.width, sh.height),
                &sh.rgba,
            )?),
            None => None,
        };
        self.pictures.insert(
            tex,
            Picture {
                tex: t,
                opaque: prepared.opaque,
                shadow,
            },
        );
        Ok(())
    }

    fn free(&mut self, tex: u32) {
        // the texture is deleted as it is dropped, here on the GL thread
        self.pictures.remove(&tex);
    }
}

#[cfg(test)]
mod tests {
    use super::{CURVE_PROGS, INSIDE, Painter, Renderer, paged};
    use crate::text::Fonts;

    /// The curves' programs apart, a refusal remembered, and what a frame made said:
    /// `tools/tern/cargo.sh test -q -p tern-home-ui render::tests::a_curve -- --ignored
    /// --test-threads=1`.
    #[test]
    #[ignore = "needs GL on this machine: run by name"]
    fn a_curve_s_programs_are_kept_apart_a_refusal_is_remembered_and_a_frame_s_own_are_said() {
        let fonts = Fonts::load().expect("the baked fonts");
        let (mut r, _) = Renderer::new(&fonts).expect("a renderer");
        assert!(r.take_lines().is_empty());
        // at rest: two of PQ's
        assert!(r.warm_more() && r.warm_more());
        assert_eq!(r.making[1].len(), 2);
        // a frame through HLG makes all of HLG's, says so once, and leaves PQ's two
        r.frame_no = 7;
        r.ensure_curve(2).expect("HLG's programs");
        assert!(r.curves[2].is_some() && r.curves[1].is_none());
        assert_eq!(r.making[1].len(), 2, "PQ's are not made again");
        assert_eq!(r.made_late().len(), CURVE_PROGS);
        let lines = r.take_lines();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].starts_with(&format!("frame 7 made {CURVE_PROGS} programs itself (hlg ")),
            "{lines:?}"
        );
        // a frame through a curve that is there says nothing and makes nothing
        r.ensure_curve(2).expect("there");
        r.ensure_curve(0).expect("there");
        assert!(r.take_lines().is_empty());
        assert_eq!(r.made_late().len(), CURVE_PROGS);
        // PQ's fourth is refused: said once, what was made kept, and not tried again
        r.refuse = Some((1, 3));
        assert!(r.warm_more(), "the third");
        assert!(
            !r.warm_more(),
            "the fourth fails, and nothing else is left to make"
        );
        assert_eq!(r.making[1].len(), 3);
        let lines = r.take_lines();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].starts_with("FAILED making PQ's program 4 of "),
            "{lines:?}"
        );
        r.refuse = None;
        assert!(r.curves[0].as_ref().is_some_and(|c| c.inside.is_some()));
        for _ in 0..3 {
            assert!(!r.warm_more());
            let why = r.ensure_curve(1).expect_err("PQ is not tried again");
            assert!(why.contains("refused"), "{why}");
        }
        assert_eq!(r.making[1].len(), 3, "nothing of it made again");
        assert!(r.take_lines().is_empty(), "said once");
        assert_eq!(r.made_late().len(), CURVE_PROGS);
        // the glass's flat inside refused: said once, and the curve is there without it (one
        // renderer to a thread)
        drop(r);
        let (mut r, _) = Renderer::new(&fonts).expect("a renderer");
        r.refuse = Some((1, INSIDE));
        for _ in 0..CURVE_PROGS {
            assert!(r.warm_more(), "HLG's are left");
        }
        assert!(r.curves[1].as_ref().is_some_and(|c| c.inside.is_none()));
        let lines = r.take_lines();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("a pane's turn through PQ is drawn whole"));
        r.ensure_curve(1).expect("there");
    }

    #[test]
    fn a_vertex_buffer_is_uploaded_in_whole_pages() {
        assert_eq!(paged(0), 1024);
        assert_eq!(paged(1), 1024);
        assert_eq!(paged(1024), 1024);
        assert_eq!(paged(1025), 2048);
        // a shape more or less seldom changes the size: 102 floats in a page of 1024
        assert_eq!(paged(42 * 102), paged(43 * 102));
        for len in [0, 1, 1023, 1024, 4097, 99_999] {
            assert!(paged(len) >= len);
            assert!(paged(len) < len + 1025);
            assert_eq!(paged(len) % 1024, 0);
        }
    }
}
