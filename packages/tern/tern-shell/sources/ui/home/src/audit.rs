// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The performance audit's harness: NOT part of the program, a test module only. It drives the front (`crate::front`) through scripted
//! scenarios against the API's fake core and fake display, with a painter that goes through
//! a frame exactly as `crate::render` does (`Renderer::draw`), as data, and counts what the
//! frame asks of the GPU and of the CPU: fill by pass and by shader, texture reads, render
//! targets, draw calls, program changes, bytes uploaded, heap allocations.
//!
//! - `audit::counts` (ignored; deterministic, no GL): the tables.
//! - `audit::timings` (ignored; needs GL on this machine): the same scenarios drawn by the
//!   real renderer (`Renderer::measure`), ms by pass and by scenario, the CPU's scene build
//!   included. Wall-clock: run it on a quiet machine.
//! - `audit::compare` (ignored; needs GL): each frame drawn twice on the same GPU, the
//!   shipped way and a candidate's (`AUDIT_CANDIDATE`, `crate::candidate`): the pixels that
//!   differ.
//! - `audit::pixels::lock` (ignored; needs GL): every frame of the scenarios drawn by the
//!   real renderer and hashed, recorded or compared with a record ([`pixels`]).
//!
//! Two switches for all of them: `AUDIT_AHEAD=off` (no picture is prepared before a frame
//! wants it: `crate::pictures`, "ahead of the focus") and `AUDIT_WARM=1` (every picture a
//! scenario's frames want is on the GPU before it is gone through, so its frames tell
//! nothing of when a picture comes). Together they show that preparing pictures ahead
//! changes no frame but in when a picture first appears: the lock recorded warm without it
//! is the lock drawn warm with it.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::{Duration, Instant};

use tern_api::CoreEvent;
use tern_api::display::Mode;
use tern_api::fake::{FakeCore, FakeDisplay};
use tern_api::input::{InputEvent, Key, KeyEvent, KeyState};
use tern_api::library::Image;
use tern_api::plane::fake::{fence, output};
use tern_api::plane::gpu::{BufferId, BufferSet};
use tern_api::plane::{Plane, PlaneEvent, Transfer};
use tern_api::settings::Value;
use tern_api::ui::{Next, Start};

use crate::candidate::Candidate;
use crate::front::Front;
use crate::frost::blur_plan;
use crate::ground::{self, Ground, Sheet, sheet_key};
use crate::levels::{self, Fresh, Kept, MAX_CAPTURES, Plan, Rect, SHARP_FROST, What};
use crate::once::{self, Marks, Sig};
use crate::paint::{FrameStats, GpuTime, Painter, Rendered};
use crate::prepare::Prepared;
use crate::render::Renderer;
use crate::scene::{Backdrop, Kind, Layer, Scene, Shape, VIEW_H, VIEW_W};
use crate::still::{self, Still, Use};
use crate::text::Fonts;

#[allow(unsafe_code)]
mod heap;
mod pixels;

use heap::heap;

// ---- what a frame costs, as data ----

/// Uniform slots of each program's fragment shader as V3D compiles it (Mesa 26.3.1's
/// compiler run over the shaders on the build machine, 2026-12-20; the figures are kept
/// here, the run's output is not in the repository): the uniform stream written per draw
/// call.
fn uniforms(prog: &str) -> u64 {
    match prog {
        "shape" => 444,
        // sRGB's (PQ's 49, HLG's 51), compiled the same way on 2026-12-23
        "inside" => 31,
        "plain" => 36,
        "text" => 36,
        "background" => 2,
        "down" => 12,
        "up" => 21,
        _ => 0,
    }
}

/// Texture reads a pixel of each kind of fill.
fn taps(kind: &str) -> f64 {
    match kind {
        "glass-flat" | "pic-round" | "plain" | "pic-plain" | "glyphs" => 1.0,
        "glass-rim" => 4.0,
        "down" => 5.0,
        "up" => 8.0,
        _ => 0.0,
    }
}

#[derive(Clone, Debug, Default)]
struct Cost {
    /// Screens of fill, by (pass, kind).
    fill: BTreeMap<(&'static str, &'static str), f64>,
    /// Frame-pass fill wholly under something opaque drawn later (a lower bound), by kind.
    hidden: BTreeMap<&'static str, f64>,
    /// Render targets drawn into (a V3D job each), levels of detail made (glGenerateMipmap).
    jobs: u32,
    mips: u32,
    draws: u32,
    switches: u32,
    /// What the draws and the program changes would be with a program for each group of
    /// shape kinds ([`group`]), the shapes kept in painter's order: a draw call is split
    /// wherever the group changes inside it.
    split_draws: u32,
    split_switches: u32,
    /// Captures made in this frame, and the jobs there would be fewer were those that
    /// neither sample one another nor overlap put through the blur's targets together.
    made: u32,
    together_saved: u32,
    vbos: u32,
    vertex_bytes: u64,
    uniform_bytes: u64,
    /// Pictures uploaded before this frame: count, bytes, the largest.
    uploads: u32,
    tex_bytes: u64,
    tex_largest: u64,
    shadows: u32,
    /// Targets allocated, textures freed.
    allocs: u32,
    frees: u32,
    captures: u32,
    capture_screens: f64,
    /// Opaque passes under a scissor (a capture's filter-down and blur passes that do not
    /// blend): each was a clear drawn as a quad, and the scissor's saving lost, until the
    /// renderer stopped clearing under a scissor.
    regional: u32,
    plates: u32,
    mixed: u32,
    still: &'static str,
    kept: u32,
    /// The still part copied while nothing moved, before this frame (`Painter::at_rest`):
    /// how many copies, and the screens of fill drawn for them. No frame's work: not in
    /// `fill`.
    rest_copies: u32,
    rest_fill: f64,
    /// How long the real renderer's copies took, sent and waited for (ms; the timings).
    rest_ms: f64,
    /// The pictures of what lies beneath a pane that may turn over the frame, blurred while
    /// nothing moved, before this frame (`Painter::turn_ahead`): how many, and the screens
    /// of fill drawn for them. No frame's work either.
    turn_made: u32,
    turn_fill: f64,
    shapes: u32,
    glyphs: u32,
    sheets: u32,
    /// Why each capture made in this frame was made again (the log's B table).
    causes: Vec<String>,
    /// Screens of the generated (black) sheet drawn under other sheets (a capture's).
    generated: f64,
    clear: bool,
    /// Heap allocations of the tick that drew it (count, bytes).
    heap: (u64, u64),
    /// Wall-clock (the timings run only): the whole tick, the painter's CPU, uploads, the
    /// GPU's passes.
    tick_ms: f64,
    paint_ms: f64,
    /// The painter's whole call: its CPU and the wait for the GPU's times.
    measure_ms: f64,
    upload_ms: f64,
    gpu: Option<GpuTime>,
    /// The frame's pixels, hashed (the pixel lock only).
    hash: Option<u64>,
    /// How the candidate's drawing of the frame differs from the shipped one's (the
    /// comparison only).
    diff: Option<pixels::Diff>,
    /// Whether the frame was drawn as a pane's turn, from what was blurred once
    /// (`crate::once`): by the model's count, and in the comparison by the candidate.
    turned: bool,
}

impl Cost {
    fn add(&mut self, pass: &'static str, kind: &'static str, screens: f64) {
        if screens > 0.0 {
            *self.fill.entry((pass, kind)).or_default() += screens;
        }
    }

    fn pass(&self, pass: &str) -> f64 {
        self.fill
            .iter()
            .filter(|((p, _), _)| *p == pass)
            .map(|(_, v)| v)
            .sum()
    }

    fn kind(&self, kind: &str) -> f64 {
        self.fill
            .iter()
            .filter(|((_, k), _)| *k == kind)
            .map(|(_, v)| v)
            .sum()
    }

    fn total(&self) -> f64 {
        self.fill.values().sum()
    }

    fn samples(&self) -> f64 {
        self.fill.iter().map(|((_, k), v)| taps(k) * v).sum()
    }

    fn hidden_total(&self) -> f64 {
        self.hidden.values().sum()
    }
}

const SCREEN: f64 = (VIEW_W * VIEW_H) as f64;

fn cut(r: Rect, to: &Rect) -> f64 {
    let w = (r.x1.min(to.x1) - r.x0.max(to.x0)).max(0.0);
    let h = (r.y1.min(to.y1) - r.y0.max(to.y0)).max(0.0);
    f64::from(w) * f64::from(h)
}

fn view() -> Rect {
    Rect::new(0.0, 0.0, VIEW_W, VIEW_H)
}

fn rect(s: &Shape) -> Rect {
    Rect::new(s.x, s.y, s.w, s.h)
}

/// The kind of fill a shape is, and for sampling glass the part of it that is the flat
/// middle (one texture read) rather than the rim (four): `crate::lens`, `shaders.rs`.
fn shape_kind(s: &Shape, plain: bool) -> (&'static str, f64) {
    match s.kind {
        Kind::Glass if s.b >= 0.5 => ("glass-still", 0.0),
        Kind::Glass => {
            let m = s.w.min(s.h);
            let bevel = (0.5 * m * crate::lens::BEVEL).clamp(0.0, crate::lens::BEVEL_MAX);
            let zone = crate::lens::SOFT_ZONE * bevel;
            let flat =
                f64::from((s.w - 2.0 * zone).max(0.0)) * f64::from((s.h - 2.0 * zone).max(0.0));
            let all = f64::from(s.w) * f64::from(s.h);
            ("glass-rim", if all > 0.0 { flat / all } else { 0.0 })
        }
        Kind::Shadow => ("shadow", 0.0),
        Kind::Fill => ("fill", 0.0),
        Kind::Art => ("art", 0.0),
        Kind::Progress => ("progress", 0.0),
        Kind::Picture if plain => ("pic-plain", 0.0),
        Kind::Picture => ("pic-round", 0.0),
        Kind::Rating => ("rating", 0.0),
    }
}

/// The program a shape would be drawn with, were the shape program split by what the kinds
/// read: no texture (shadow, fill, progress), a picture or its stand-in art, the glass, a
/// rating's icon.
fn group(kind: Kind) -> &'static str {
    match kind {
        Kind::Shadow | Kind::Fill | Kind::Progress => "flat",
        Kind::Picture | Kind::Art => "picture",
        Kind::Glass => "glass",
        Kind::Rating => "rating",
    }
}

/// One thing beneath a capture, as its signature takes it (`levels::signature`).
#[derive(Clone, Debug, PartialEq)]
struct Thing {
    layer: usize,
    kind: &'static str,
    place: [u32; 4],
    look: Vec<u32>,
    /// The layer's opacity and the shape's.
    shown: [u32; 2],
    fade: Option<(u32, u32)>,
}

#[derive(Clone, Debug, PartialEq)]
struct Beneath {
    region: [u32; 4],
    ground: u64,
    lower: Vec<u64>,
    things: Vec<Thing>,
}

fn bits(r: &Rect) -> [u32; 4] {
    [
        r.x0.to_bits(),
        r.y0.to_bits(),
        r.x1.to_bits(),
        r.y1.to_bits(),
    ]
}

/// What is beneath capture `k` over `region`, as `levels::signature` hashes it.
fn beneath(
    scene: &Scene,
    plan: &Plan,
    k: usize,
    region: &Rect,
    ground: u64,
    lower: &[u64],
) -> Beneath {
    let mut things = Vec::new();
    // only the lower captures a piece of glass beneath this one samples (`levels::signature`)
    let mut sampled: Vec<u64> = Vec::new();
    let upto = plan.captures.get(k).map_or(0, |c| c.draws);
    for d in plan.draws.iter().take(upto) {
        let l = &scene.layers[d.layer];
        let fade = l.fade.map(|(a, b)| (a.to_bits(), b.to_bits()));
        let shown = |mut r: Rect| {
            if let Some((top, bottom)) = l.fade
                && bottom > top
            {
                r.y0 = r.y0.max(top);
            }
            r
        };
        match d.what {
            What::Shapes { start, end } => {
                for s in &l.shapes[start..end] {
                    let clear = s.kind != Kind::Glass && s.color.iter().all(|c| *c <= 0.0);
                    if s.opacity <= 0.0 || clear || !shown(rect(s)).overlaps(region) {
                        continue;
                    }
                    if s.kind == Kind::Glass && s.b < 0.5 && s.opacity > 0.0 && d.level > 0 {
                        sampled.extend(lower.get(d.level - 1));
                    }
                    let mut look: Vec<u32> = vec![s.radius.to_bits(), s.a.to_bits(), s.b.to_bits()];
                    look.extend(s.color.iter().map(|c| c.to_bits()));
                    if let Some(p) = s.pic {
                        look.push(p.tex);
                        look.extend(p.uv.iter().map(|c| c.to_bits()));
                    }
                    things.push(Thing {
                        layer: d.layer,
                        kind: match shape_kind(s, false).0 {
                            "glass-rim" => "glass",
                            "pic-round" => "picture",
                            k => k,
                        },
                        place: bits(&rect(s)),
                        look,
                        shown: [l.alpha.to_bits(), s.opacity.to_bits()],
                        fade,
                    });
                }
            }
            What::Glyphs => {
                for g in &l.glyphs {
                    let r = Rect::new(g.x, g.y, g.w, g.h);
                    if !shown(r).overlaps(region) {
                        continue;
                    }
                    let mut look: Vec<u32> = g.atlas.to_vec();
                    look.extend(g.color.iter().map(|c| c.to_bits()));
                    things.push(Thing {
                        layer: d.layer,
                        kind: "glyphs",
                        place: bits(&r),
                        look,
                        shown: [l.alpha.to_bits(), 1f32.to_bits()],
                        fade,
                    });
                }
            }
        }
    }
    Beneath {
        region: bits(region),
        ground,
        lower: sampled,
        things,
    }
}

/// Why a capture was made again: what differs between what it held and what it holds.
fn cause(was: Option<&Beneath>, now: &Beneath) -> String {
    let Some(was) = was else {
        return "first".to_string();
    };
    let mut why: Vec<String> = Vec::new();
    if was.region != now.region {
        why.push("its glass moved".to_string());
    }
    if was.ground != now.ground {
        why.push("the ground (a backdrop fading)".to_string());
    }
    if was.lower != now.lower {
        why.push("a lower capture".to_string());
    }
    if was.things.len() != now.things.len() {
        why.push(format!(
            "things beneath {} -> {}",
            was.things.len(),
            now.things.len()
        ));
    } else {
        let mut moved: BTreeMap<&str, u32> = BTreeMap::new();
        let mut faded: BTreeMap<&str, u32> = BTreeMap::new();
        let mut looked: BTreeMap<&str, u32> = BTreeMap::new();
        let mut index = 0u32;
        for (a, b) in was.things.iter().zip(&now.things) {
            if a == b {
                continue;
            }
            if a.place != b.place {
                *moved.entry(b.kind).or_default() += 1;
            } else if a.shown != b.shown || a.fade != b.fade {
                *faded.entry(b.kind).or_default() += 1;
            } else if a.look != b.look || a.kind != b.kind {
                *looked.entry(b.kind).or_default() += 1;
            } else {
                index += 1;
            }
        }
        // how big the largest change is: a place in pixels, a look or opacity in its own unit
        let mut place = 0f32;
        let mut look = 0f32;
        let mut what = "";
        let gap = |x: &u32, y: &u32| (f32::from_bits(*x) - f32::from_bits(*y)).abs();
        for (a, b) in was.things.iter().zip(&now.things) {
            for (x, y) in a.place.iter().zip(&b.place) {
                place = place.max(gap(x, y));
            }
            let fa = a.fade.map_or([0, 0], |f| [f.0, f.1]);
            let fb = b.fade.map_or([0, 0], |f| [f.0, f.1]);
            for (x, y) in fa.iter().zip(&fb) {
                place = place.max(gap(x, y));
            }
            for (x, y) in a.shown.iter().zip(&b.shown) {
                look = look.max(gap(x, y));
            }
            // a shape's radius, a, b, colour and uv are floats, as a glyph's colour is; a
            // picture's texture and a glyph's place in the atlas count as a whole change
            let glyph = b.kind == "glyphs";
            for (i, (x, y)) in a.look.iter().zip(&b.look).enumerate() {
                if x == y {
                    continue;
                }
                let float = if glyph { i >= 4 } else { i != 7 };
                let d = if float { gap(x, y) } else { 1.0 };
                if d > look {
                    look = d;
                    if std::env::var_os("AUDIT_WHOSE").is_some() {
                        let f = |v: u32| f32::from_bits(v);
                        println!(
                            "  changed: {} {:.0}x{:.0} at {:.0},{:.0} field {i}: {:.4} -> {:.4}; region {:.0}x{:.0} at {:.0},{:.0}",
                            b.kind,
                            f(b.place[2]) - f(b.place[0]),
                            f(b.place[3]) - f(b.place[1]),
                            f(b.place[0]),
                            f(b.place[1]),
                            f(*x),
                            f(*y),
                            f(now.region[2]) - f(now.region[0]),
                            f(now.region[3]) - f(now.region[1]),
                            f(now.region[0]),
                            f(now.region[1]),
                        );
                    }
                    what = match (glyph, i) {
                        (false, 0) => " radius",
                        (false, 1) => " a",
                        (false, 2) => " b",
                        (false, 3..=5) => " colour",
                        (false, 6) => " colour's alpha",
                        (false, 7) => " texture",
                        (false, _) => " uv",
                        (true, _) => " glyph",
                    };
                }
            }
            if a.look.len() != b.look.len() {
                look = 1.0;
            }
        }
        let size = match (place, look) {
            (p, l) if p >= 1.0 || l >= 1.0 / 255.0 => "",
            (p, l) if p >= 1.0 / 16.0 || l >= 1.0 / 4096.0 => " [small: under 1 px and 1/255]",
            _ => " [tiny: under 1/16 px and 1/4096]",
        };
        let list = |m: &BTreeMap<&str, u32>| m.keys().copied().collect::<Vec<_>>().join("+");
        if !moved.is_empty() {
            why.push(format!("moved: {}", list(&moved)));
        }
        if !faded.is_empty() {
            why.push(format!("faded: {}", list(&faded)));
        }
        if !looked.is_empty() {
            why.push(format!("changed: {}", list(&looked)));
        }
        if index > 0 {
            why.push("ONLY the layer's index".to_string());
        }
        if let Some(last) = why.last_mut() {
            if !looked.is_empty() && !what.is_empty() {
                last.push_str(" (its");
                last.push_str(what);
                last.push(')');
            }
            last.push_str(size);
        }
    }
    if why.is_empty() {
        why.push(
            "nothing beneath differs from the frame before (kept from an older frame)".to_string(),
        );
    }
    why.join("; ")
}

/// A kept plate: its sheet's key, the frost, the frame last used.
struct Plate {
    key: u64,
    frost: u32,
    used: u64,
}

/// The renderer's state, as `crate::render::Renderer` keeps it, without GL.
#[derive(Default)]
struct Model {
    pics: HashMap<u32, (u32, u32, bool)>,
    plates: Vec<Plate>,
    mixed: Option<u64>,
    sharp0: Option<u64>,
    sharp0_made: bool,
    levels: [Option<Kept>; MAX_CAPTURES],
    level_sharp: [bool; MAX_CAPTURES],
    still: Option<Still>,
    last_running: Vec<u64>,
    /// What each blurred picture of a pane's turn holds, by `once::Picture::index`.
    turn: [Option<Sig>; 4],
    frame_no: u64,
    prog: &'static str,
    /// The program in use, were the shape program split by group ([`group`]).
    split_prog: &'static str,
    /// What each capture held beneath it at the frame before: its region, the ground's
    /// signature, and each thing drawn before it that shows in its region.
    beneath: Vec<Option<Beneath>>,
    /// What was uploaded or freed since the last frame.
    pending: Cost,
}

const PLATES: usize = 6;

/// The whole frame, as a shape.
fn whole() -> Shape {
    Shape::new(Kind::Fill, 0.0, 0.0, VIEW_W, VIEW_H, 0.0)
}

/// The ground's sheets as they lie in the frame, for [`Model::hidden`].
fn ground_items(scene: &Scene, ground: &Ground) -> Vec<(Rect, &'static str, Option<Rect>)> {
    let of = |sheet: &Sheet| match *sheet {
        Sheet::Generated => view(),
        Sheet::Picture(i) => scene.background.get(i).map_or(Rect::EMPTY, rect),
    };
    let sheets = ground.sheets.iter();
    sheets.map(|(s, _)| (of(s), "plain", None)).collect()
}

impl Model {
    fn use_prog(&mut self, c: &mut Cost, prog: &'static str) {
        if self.prog != prog {
            self.prog = prog;
            c.switches += 1;
        }
        c.draws += 1;
        c.uniform_bytes += uniforms(prog) * 4;
    }

    /// A draw with `prog`, as it would be were the shape program split by group: the same
    /// draw, for every program but the shape's.
    fn split_prog(&mut self, c: &mut Cost, prog: &'static str) {
        if self.split_prog != prog {
            self.split_prog = prog;
            c.split_switches += 1;
        }
        c.split_draws += 1;
    }

    /// A draw of any program but the shape's.
    fn draw_with(&mut self, c: &mut Cost, prog: &'static str) {
        self.use_prog(c, prog);
        self.split_prog(c, prog);
    }

    /// `crate::render`'s `pass` and `blur_in`: the passes over `part` of the frame.
    fn blur_in(&mut self, c: &mut Cost, pass: &'static str, frost: f32, part: f64) {
        let one = |m: &mut Model, c: &mut Cost, prog: &'static str, scale: f64| {
            c.jobs += 1;
            m.draw_with(c, prog);
            c.add(pass, prog, part * scale);
        };
        match blur_plan(frost).levels {
            0 => {}
            1 => {
                one(self, c, "down", 1.0 / 64.0);
                one(self, c, "up", 1.0 / 16.0);
            }
            _ => {
                one(self, c, "down", 1.0 / 64.0);
                one(self, c, "down", 1.0 / 256.0);
                one(self, c, "up", 1.0 / 64.0);
                one(self, c, "up", 1.0 / 16.0);
            }
        }
    }

    fn ensure_plate(&mut self, c: &mut Cost, scene: &Scene, sheet: Sheet) -> bool {
        let key = sheet_key(scene, sheet);
        let frame = self.frame_no;
        let frost = scene.frost.to_bits();
        if let Some(p) = self
            .plates
            .iter_mut()
            .find(|p| p.key == key && p.frost == frost)
        {
            p.used = frame;
            return true;
        }
        let at = if self.plates.len() < PLATES {
            // its target was made at the start (`Renderer::make_spares`)
            self.plates.push(Plate {
                key,
                frost: u32::MAX,
                used: frame,
            });
            self.plates.len() - 1
        } else {
            match self
                .plates
                .iter()
                .enumerate()
                .filter(|(_, p)| p.used < frame)
                .min_by_key(|(_, p)| p.used)
                .map(|(i, _)| i)
            {
                Some(i) => i,
                None => return false,
            }
        };
        c.jobs += 1;
        match sheet {
            Sheet::Generated => {
                self.draw_with(c, "background");
                c.add("ground", "background", 1.0 / 16.0);
            }
            Sheet::Picture(i) => {
                if let Some(s) = scene.background.get(i) {
                    c.vbos += 1;
                    c.vertex_bytes += 6 * 17 * 4;
                    self.draw_with(c, "plain");
                    c.add("ground", "plain", cut(rect(s), &view()) / SCREEN / 16.0);
                }
            }
        }
        self.blur_in(c, "ground", scene.frost, 1.0);
        c.mips += 1;
        c.plates += 1;
        let p = &mut self.plates[at];
        p.key = key;
        p.frost = frost;
        p.used = frame;
        true
    }

    /// `lay_sharp`: the ground's sheets into the bound target, over `region`, at `scale`
    /// (the target's area over the frame's).
    #[allow(clippy::too_many_arguments)]
    fn lay_sharp(
        &mut self,
        c: &mut Cost,
        pass: &'static str,
        scene: &Scene,
        ground: &Ground,
        region: &Rect,
        scale: f64,
        whole: bool,
    ) {
        for (n, (sheet, o)) in ground.sheets.iter().enumerate() {
            if whole && n == 0 && *sheet == Sheet::Generated && *o >= 1.0 {
                // a clear: no fill, no draw (`Renderer::lay_sharp`)
                continue;
            }
            let r = match *sheet {
                Sheet::Generated => view(),
                Sheet::Picture(i) => scene.background.get(i).map_or(Rect::EMPTY, rect),
            };
            self.draw_with(c, "plain");
            c.add(pass, "plain", cut(r, region) / SCREEN * scale);
            if *sheet == Sheet::Generated && ground.sheets.len() > 1 {
                // black under a sheet that covers it, drawn (under a scissor)
                c.generated += cut(r, region) / SCREEN * scale;
            }
        }
    }

    fn ensure_zero(&mut self, c: &mut Cost, scene: &Scene, ground: &Ground) {
        if ground.sheets.is_empty() {
            return;
        }
        let sig = {
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut h = DefaultHasher::new();
            ground.signature(scene).hash(&mut h);
            scene.frost.to_bits().hash(&mut h);
            h.finish()
        };
        if !scene.blur {
            if self.sharp0 != Some(sig) {
                if !self.sharp0_made {
                    self.sharp0_made = true;
                    c.allocs += 1;
                }
                c.jobs += 1;
                self.lay_sharp(c, "ground", scene, ground, &view(), 0.25, true);
                self.sharp0 = Some(sig);
            }
            return;
        }
        let mut ready = true;
        for (s, _) in &ground.sheets {
            ready &= self.ensure_plate(c, scene, *s);
        }
        for i in &ground.ahead {
            self.ensure_plate(c, scene, Sheet::Picture(*i));
        }
        if !ready || ground.single().is_some() {
            return;
        }
        if self.mixed != Some(sig) {
            // its target was made at the start (`Renderer::make_spares`)
            c.jobs += 1;
            for _ in &ground.sheets {
                self.draw_with(c, "plain");
                c.add("ground", "plain", 1.0 / 16.0);
            }
            c.mips += 1;
            c.mixed += 1;
            self.mixed = Some(sig);
        }
    }

    /// Draw `d` of the plan over `region` at `scale`: its fill by kind, its program.
    #[allow(clippy::too_many_arguments)]
    fn draw_one(
        &mut self,
        c: &mut Cost,
        pass: &'static str,
        scene: &Scene,
        d: &levels::Draw,
        region: &Rect,
        scale: f64,
        count: bool,
    ) {
        let layer = &scene.layers[d.layer];
        match d.what {
            What::Shapes { start, end } => {
                let shapes = &layer.shapes[start..end];
                let plain = d.tex != 0 && shapes.iter().all(|s| s.radius <= 0.0);
                if d.tex != 0 && !self.pics.contains_key(&d.tex) {
                    return;
                }
                self.use_prog(c, if plain { "plain" } else { "shape" });
                if plain {
                    self.split_prog(c, "plain");
                } else {
                    // a draw for each run of one group, in the order they are painted
                    let mut last = None;
                    for s in shapes {
                        let g = group(s.kind);
                        if last != Some(g) {
                            last = Some(g);
                            self.split_prog(c, g);
                        }
                    }
                }
                for s in shapes {
                    let a = cut(rect(s), region) / SCREEN * scale;
                    let (kind, flat) = shape_kind(s, plain);
                    if kind == "glass-rim" {
                        c.add(pass, "glass-flat", a * flat);
                        c.add(pass, "glass-rim", a * (1.0 - flat));
                    } else {
                        c.add(pass, kind, a);
                    }
                }
                if count {
                    c.shapes += shapes.len() as u32;
                }
            }
            What::Glyphs => {
                self.draw_with(c, "text");
                for g in &layer.glyphs {
                    let a = cut(Rect::new(g.x, g.y, g.w, g.h), region) / SCREEN * scale;
                    c.add(pass, "glyphs", a);
                }
                if count {
                    c.glyphs += layer.glyphs.len() as u32;
                }
            }
        }
    }

    /// `Renderer::capture_into`: the ground and the frame's first `draws` draw calls over
    /// `region`, blurred.
    #[allow(clippy::too_many_arguments)]
    fn capture(
        &mut self,
        c: &mut Cost,
        draws: usize,
        plan: &Plan,
        scene: &Scene,
        ground: &Ground,
        region: &Rect,
    ) {
        let sharp = scene.frost <= SHARP_FROST;
        let scale = if !scene.blur || sharp {
            0.25
        } else {
            1.0 / 16.0
        };
        c.captures += 1;
        let part = cut(*region, &view()) / SCREEN;
        c.capture_screens += part;
        c.jobs += 1;
        self.lay_sharp(c, "captures", scene, ground, region, scale, false);
        for d in plan.draws.iter().take(draws) {
            self.draw_one(c, "captures", scene, d, region, scale, false);
        }
        if !scene.blur {
            return;
        }
        if sharp {
            c.jobs += 1;
            c.regional += 1;
            self.draw_with(c, "down");
            c.add("captures", "down", part / 16.0);
        }
        self.blur_in(c, "captures", scene.frost, part);
        let b = blur_plan(scene.frost);
        // the passes that do not blend: every down pass, an up pass at full weight
        c.regional += match b.levels {
            0 => 0,
            1 => 1 + u32::from(b.weight >= 1.0),
            _ => 3 + u32::from(b.weight >= 1.0),
        };
        c.mips += 1;
    }

    /// `scene` as it is counted, which is as it is drawn (`Renderer::seen`): a backdrop held
    /// twice in a row laid once.
    fn seen<'a>(&self, scene: &'a Scene) -> Cow<'a, Scene> {
        let opaque = |t| self.pics.get(&t).is_some_and(|p| p.2);
        match ground::merged(&scene.background, opaque) {
            Some(b) => Cow::Owned(ground::with_background(scene, b)),
            None => Cow::Borrowed(scene),
        }
    }

    /// `Renderer::turning`, for Settings' own turn (the wizard's is a candidate's, and
    /// counted as it ships).
    fn turning(&self, scene: &Scene, plan: &Plan) -> Option<Marks> {
        let turn = scene.turn.as_deref().filter(|t| !t.over_fades)?;
        let now = turn.now?;
        let sigs = once::sigs(scene, turn);
        once::pictures(turn)
            .iter()
            .all(|p| self.turn[p.index()].map(|h| h.turn) == Some(sigs[p.index()].turn))
            .then(|| once::marks(scene, plan, now))
            .flatten()
    }

    /// `Renderer::draw_turn`, as data: the scrim and the shadows before the pane's glass
    /// round its flat inside, the glass's rim, its inside by the small program. What it
    /// draws, for [`Model::hidden`].
    fn draw_turn(
        &mut self,
        c: &mut Cost,
        plan: &Plan,
        scene: &Scene,
        m: &Marks,
    ) -> Vec<(Rect, &'static str, Option<Rect>)> {
        let mut items = Vec::new();
        let of = |r: [f32; 4]| Rect::new(r[0], r[1], r[2] - r[0], r[3] - r[1]);
        let area = |r: &Rect| cut(*r, &view()) / SCREEN;
        let layer = &scene.layers[plan.draws[m.glass].layer];
        let glass = &layer.shapes[m.shape];
        let (_, inside) = once::parts(glass, m.inset);
        // its own vertices: the glass in five parts, the scrim in four
        c.vbos += 1;
        c.vertex_bytes += 9 * 6 * 17 * 4;
        for (d, draw) in plan.draws.iter().enumerate() {
            if d == m.scrim {
                self.draw_with(c, "plain");
                c.shapes += 1;
                for r in once::round(&scene.layers[m.scrim_layer].shapes[0], inside).map(of) {
                    c.add("frame", "plain", area(&r));
                    items.push((r, "plain", None));
                }
                continue;
            }
            if d != m.glass {
                self.draw_one(c, "frame", scene, draw, &view(), 1.0, true);
                self.items(scene, draw, &mut items);
                continue;
            }
            let What::Shapes { start, end } = draw.what else {
                continue;
            };
            let part = |start, end| levels::Draw {
                what: What::Shapes { start, end },
                ..*draw
            };
            if start < m.shape {
                let shadows = part(start, m.shape);
                if m.folded {
                    // a draw under each of four scissors
                    for (n, r) in once::round(&whole(), inside).map(of).iter().enumerate() {
                        self.draw_one(c, "frame", scene, &shadows, r, 1.0, n == 0);
                    }
                    for s in &layer.shapes[start..m.shape] {
                        for r in once::round(s, inside).map(of) {
                            items.push((r, "shadow", None));
                        }
                    }
                } else {
                    self.draw_one(c, "frame", scene, &shadows, &view(), 1.0, true);
                    self.items(scene, &shadows, &mut items);
                }
            }
            self.use_prog(c, "shape");
            self.split_prog(c, "glass");
            // the strips are the glass's own program's, the few pixels between the lens's soft
            // zone and the flat inside too: counted as the rest of the rim
            for r in once::round(glass, inside).map(of) {
                c.add("frame", "glass-rim", area(&r));
                items.push((r, "glass", None));
            }
            self.draw_with(c, "inside");
            c.add("frame", "glass-flat", area(&of(inside)));
            items.push((of(inside), "glass", self.opaque_of(layer, glass)));
            c.shapes += 1;
            if m.shape + 1 < end {
                let rest = part(m.shape + 1, end);
                self.draw_one(c, "frame", scene, &rest, &view(), 1.0, true);
                self.items(scene, &rest, &mut items);
            }
        }
        items
    }

    /// `Renderer::prepare_turn`, as data: while nothing moves, one picture a call of what
    /// lies beneath a pane that may turn over this frame, booked to the frame that comes
    /// next (`Cost::turn_made`). Whether more remains.
    fn turn_ahead(&mut self, scene: &Scene) -> bool {
        let scene = &*self.seen(scene);
        let Some(turn) = scene.turn.as_deref().filter(|t| !t.over_fades) else {
            return false;
        };
        if !scene.blur || scene.backdrop != Backdrop::Background {
            return false;
        }
        let sigs = once::sigs(scene, turn);
        let next = once::pictures(turn)
            .iter()
            .copied()
            .find(|p| self.turn[p.index()] != Some(sigs[p.index()]));
        let mut c = Cost::default();
        if let Some(p) = next {
            let (page, over) = p.holds();
            let under = once::beneath(scene, turn, page, over);
            let (plan, ground) = self.captures_at_rest(&mut c, &under);
            let region = once::region(scene, turn);
            self.capture(&mut c, plan.draws.len(), &plan, &under, &ground, &region);
            self.turn[p.index()] = Some(sigs[p.index()]);
            self.pending.turn_made += 1;
        } else {
            // the captures of the frame that shows, where making the pictures took their place
            self.captures_at_rest(&mut c, scene);
        }
        self.pending.turn_fill += c.total();
        next.is_some()
    }

    /// The captures of `scene` made where what they hold changed, for no frame: its plan and
    /// its ground.
    fn captures_at_rest(&mut self, c: &mut Cost, scene: &Scene) -> (Plan, Ground) {
        let mut plan = levels::plan(scene);
        plan.truncate(MAX_CAPTURES);
        let ground = ground::ground(scene, |t| self.pics.get(&t).is_some_and(|p| p.2));
        self.ensure_zero(c, scene, &ground);
        let mut sigs: Vec<u64> = Vec::new();
        for k in 0..plan.captures.len() {
            match levels::fresh(self.levels[k], scene, &plan, k, &sigs) {
                Fresh::Keep(sig) => sigs.push(sig),
                Fresh::Capture(kept) => {
                    self.capture(
                        c,
                        plan.captures[k].draws,
                        &plan,
                        scene,
                        &ground,
                        &kept.region,
                    );
                    self.levels[k] = Some(kept);
                    sigs.push(kept.sig);
                }
            }
        }
        (plan, ground)
    }

    /// What of the frame pass's fill lies wholly under something opaque drawn after it: the
    /// items in order (their rectangle, their kind, the rectangle they cover opaquely).
    fn hidden(c: &mut Cost, items: &[(Rect, &'static str, Option<Rect>)]) {
        const CELL: f32 = 8.0;
        const W: usize = (VIEW_W / CELL) as usize;
        const H: usize = (VIEW_H / CELL) as usize;
        let mut covered = vec![false; W * H];
        let cells = |r: &Rect, inner: bool| -> (usize, usize, usize, usize) {
            if r.is_empty() {
                return (0, 0, 0, 0);
            }
            let (x0, y0, x1, y1) = if inner {
                (
                    (r.x0 / CELL).ceil(),
                    (r.y0 / CELL).ceil(),
                    (r.x1 / CELL).floor(),
                    (r.y1 / CELL).floor(),
                )
            } else {
                (
                    (r.x0 / CELL).round(),
                    (r.y0 / CELL).round(),
                    (r.x1 / CELL).round(),
                    (r.y1 / CELL).round(),
                )
            };
            let cl = |v: f32, m: usize| v.clamp(0.0, m as f32) as usize;
            (cl(x0, W), cl(y0, H), cl(x1, W), cl(y1, H))
        };
        let cell = f64::from(CELL * CELL) / SCREEN;
        for (r, kind, opaque) in items.iter().rev() {
            let (x0, y0, x1, y1) = cells(r, false);
            let mut n = 0u32;
            for y in y0..y1 {
                for x in x0..x1 {
                    n += u32::from(covered[y * W + x]);
                }
            }
            if n > 0 {
                *c.hidden.entry(kind).or_default() += f64::from(n) * cell;
            }
            if let Some(o) = opaque {
                let (x0, y0, x1, y1) = cells(o, true);
                for y in y0..y1 {
                    for x in x0..x1 {
                        covered[y * W + x] = true;
                    }
                }
            }
        }
    }

    /// A shape's rectangle covered opaquely, if it is opaque (`shaders.rs`: sampling glass,
    /// the stand-in art, an opaque picture and an opaque fill write alpha 1 inside their
    /// outline), inset past its rounded corners.
    fn opaque_of(&self, layer: &Layer, s: &Shape) -> Option<Rect> {
        if layer.alpha < 0.999 || s.opacity < 0.999 {
            return None;
        }
        let solid = match s.kind {
            Kind::Glass => s.b < 0.5,
            Kind::Art => true,
            Kind::Fill => s.color[3] >= 0.999,
            Kind::Picture => {
                s.color[3] >= 0.999
                    && s.pic
                        .is_some_and(|p| self.pics.get(&p.tex).is_some_and(|t| t.2))
            }
            Kind::Shadow | Kind::Progress | Kind::Rating => false,
        };
        if !solid {
            return None;
        }
        let r = s.radius.min(0.5 * s.w.min(s.h)).max(0.0);
        let inset = if r > 0.0 { 0.35 * r + 1.0 } else { 0.0 };
        let mut o = rect(s).grow(-inset);
        if let Some((_, bottom)) = layer.fade {
            o.y0 = o.y0.max(bottom);
        }
        (!o.is_empty()).then_some(o)
    }

    /// `Renderer::draw`, as data.
    fn frame(&mut self, scene: &Scene) -> Cost {
        self.frame_no += 1;
        let mut c = std::mem::take(&mut self.pending);
        c.clear = scene.backdrop == Backdrop::Clear;
        let mut plan = levels::plan(scene);
        plan.truncate(MAX_CAPTURES);
        // `upload`: every draw's vertices, and each background picture's
        let (mut shape_floats, mut glyph_floats) = (scene.background.len() * 6 * 17, 0);
        for d in &plan.draws {
            let l = &scene.layers[d.layer];
            match d.what {
                What::Shapes { start, end } => shape_floats += (end - start) * 6 * 17,
                What::Glyphs => glyph_floats += l.glyphs.len() * 6 * 8,
            }
        }
        // one buffer for all the shapes and one for all the glyphs, each in whole pages
        for floats in [shape_floats, glyph_floats] {
            if floats > 0 {
                c.vbos += 1;
                c.vertex_bytes += crate::render::paged(floats) as u64 * 4;
            }
        }
        let ground = ground::ground(scene, |t| self.pics.get(&t).is_some_and(|p| p.2));
        c.sheets = ground.sheets.len() as u32;
        // the generated background is made and drawn with the buffers, before any frame
        // (`Renderer::make_frame_spares`): no frame pays for it
        self.ensure_zero(&mut c, scene, &ground);
        if !scene.blur && !plan.captures.is_empty() {
            // every capture's sharp target at the first frame that has one
            for made in self.level_sharp.iter_mut() {
                if !*made {
                    *made = true;
                    c.allocs += 1;
                }
            }
        }
        let mut sigs: Vec<u64> = Vec::new();
        let ground_sig = {
            use std::hash::{DefaultHasher, Hasher};
            let mut h = DefaultHasher::new();
            levels::background_into(scene, &mut h);
            h.finish()
        };
        let mut held: Vec<Option<Beneath>> = Vec::new();
        // the captures made in this frame that could share their blur passes: each neither
        // samples another of the batch nor overlaps it
        let mut batch: Vec<usize> = Vec::new();
        let shared = match (scene.blur, blur_plan(scene.frost).levels) {
            (false, _) | (true, 0) => 0,
            (true, 1) => 1,
            (true, _) => 3,
        };
        let marks = self.turning(scene, &plan);
        for k in 0..plan.captures.len() {
            if marks.is_some_and(|m| m.level == k + 1) {
                // laid from the two blurred pictures (`Renderer::lay_turn`): no capture
                c.jobs += 1;
                for _ in 0..2 {
                    self.draw_with(&mut c, "plain");
                    c.add("captures", "plain", 1.0 / 16.0);
                }
                c.mips += 1;
                self.levels[k] = None;
                // no frame's signature: what samples it is made again in every frame
                sigs.push(self.frame_no);
                held.push(None);
                continue;
            }
            let region = plan.captures[k].region;
            let now = beneath(scene, &plan, k, &region, ground_sig, &sigs);
            match levels::fresh(self.levels[k], scene, &plan, k, &sigs) {
                Fresh::Keep(sig) => sigs.push(sig),
                Fresh::Capture(kept) => {
                    let draws = plan.captures[k].draws;
                    self.capture(&mut c, draws, &plan, scene, &ground, &kept.region);
                    c.made += 1;
                    let apart = batch.iter().all(|j| {
                        let samples = plan
                            .draws
                            .iter()
                            .take(plan.captures[k].draws)
                            .any(|d| d.level == j + 1);
                        let other = self.levels[*j].map_or(Rect::EMPTY, |l| l.region);
                        !samples && cut(other, &kept.region) <= 0.0
                    });
                    if apart && !batch.is_empty() {
                        c.together_saved += shared;
                    } else {
                        batch.clear();
                    }
                    batch.push(k);
                    self.levels[k] = Some(kept);
                    sigs.push(kept.sig);
                    let was = self.beneath.get(k).and_then(Option::as_ref);
                    c.causes
                        .push(format!("capture {}: {}", k + 1, cause(was, &now)));
                }
            }
            held.push(Some(now));
        }
        self.beneath = held;
        if let Some(m) = marks {
            // a frame of a pane's turn: no still part
            self.last_running.clear();
            c.turned = true;
            c.still = "turn";
            c.jobs += 1;
            self.lay_sharp(&mut c, "frame", scene, &ground, &view(), 1.0, true);
            let mut items = ground_items(scene, &ground);
            items.extend(self.draw_turn(&mut c, &plan, scene, &m));
            Model::hidden(&mut c, &items);
            return c;
        }
        let fb = (VIEW_W as u32, VIEW_H as u32);
        let now = still::running(scene, &plan, &sigs, fb);
        let steps = still::steps(&plan);
        let sizes = still::sizes(scene, &plan);
        let mut from = 0;
        match still::choose(self.still, &self.last_running, &now, |n| sizes.cost(n)) {
            Use::Draw => c.still = "draw",
            Use::Lay(n) => {
                from = n;
                c.still = "lay";
            }
            Use::Make(n) => {
                // its target was made with the buffers (`Renderer::make_frame_spares`)
                c.jobs += 1;
                if scene.backdrop == Backdrop::Background {
                    self.lay_sharp(&mut c, "still", scene, &ground, &view(), 1.0, true);
                }
                for (_, d) in &still::span(&plan, &steps, 0, n) {
                    self.draw_one(&mut c, "still", scene, d, &view(), 1.0, true);
                }
                self.still = Some(Still {
                    steps: n,
                    sig: now[n - 1],
                });
                from = n;
                c.still = "make";
            }
        }
        self.last_running = now;
        c.jobs += 1;
        let mut items: Vec<(Rect, &'static str, Option<Rect>)> = Vec::new();
        if from > 0 {
            self.draw_with(&mut c, "plain");
            c.add("frame", "plain", 1.0);
            c.kept = from as u32;
            items.push((view(), "plain", None));
        } else if scene.backdrop == Backdrop::Background {
            self.lay_sharp(&mut c, "frame", scene, &ground, &view(), 1.0, true);
            items.extend(ground_items(scene, &ground));
        }
        for (_, d) in &still::span(&plan, &steps, from, steps.len()) {
            self.draw_one(&mut c, "frame", scene, d, &view(), 1.0, true);
            self.items(scene, d, &mut items);
        }
        Model::hidden(&mut c, &items);
        c
    }

    /// What draw `d` of the frame draws, for [`Model::hidden`].
    fn items(
        &self,
        scene: &Scene,
        d: &levels::Draw,
        items: &mut Vec<(Rect, &'static str, Option<Rect>)>,
    ) {
        let layer = &scene.layers[d.layer];
        match d.what {
            What::Shapes { start, end } => {
                let shapes = &layer.shapes[start..end];
                let plain = d.tex != 0 && shapes.iter().all(|s| s.radius <= 0.0);
                for s in shapes {
                    let kind = match shape_kind(s, plain).0 {
                        "glass-rim" => "glass",
                        k => k,
                    };
                    items.push((rect(s), kind, self.opaque_of(layer, s)));
                }
            }
            What::Glyphs => {
                for g in &layer.glyphs {
                    items.push((Rect::new(g.x, g.y, g.w, g.h), "glyphs", None));
                }
            }
        }
    }

    fn uploaded(&mut self, tex: u32, image: &Image) {
        let opaque = image.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
        self.pics.insert(tex, (image.width, image.height, opaque));
        let bytes = u64::from(image.width) * u64::from(image.height) * 4;
        self.pending.uploads += 1;
        self.pending.tex_bytes += bytes;
        self.pending.tex_largest = self.pending.tex_largest.max(bytes);
        if !opaque {
            self.pending.shadows += 1;
        }
    }

    /// `Renderer::settle`, as data: the copy made while nothing moves, booked to the frame
    /// that comes next (`Cost::rest_copies`), none of its fill a frame's; and a turn's
    /// pictures let go where none can begin.
    fn settle(&mut self, scene: &Scene) {
        if scene.turn.as_deref().is_none_or(|t| t.over_fades) {
            self.turn = [None; 4];
        }
        let mut plan = levels::plan(scene);
        plan.truncate(MAX_CAPTURES);
        let mut sigs: Vec<u64> = Vec::new();
        for (k, level) in self.levels.iter().enumerate().take(plan.captures.len()) {
            match levels::fresh(*level, scene, &plan, k, &sigs) {
                Fresh::Keep(sig) => sigs.push(sig),
                Fresh::Capture(_) => return,
            }
        }
        let fb = (VIEW_W as u32, VIEW_H as u32);
        let now = still::running(scene, &plan, &sigs, fb);
        if now != self.last_running {
            return;
        }
        let sizes = still::sizes(scene, &plan);
        let Some(n) = still::settle(self.still, &now, sizes.big, |n| sizes.cost(n)) else {
            return;
        };
        let ground = ground::ground(scene, |t| self.pics.get(&t).is_some_and(|p| p.2));
        let mut c = Cost::default();
        if scene.backdrop == Backdrop::Background {
            self.lay_sharp(&mut c, "still", scene, &ground, &view(), 1.0, true);
        }
        for (_, d) in &still::span(&plan, &still::steps(&plan), 0, n) {
            self.draw_one(&mut c, "still", scene, d, &view(), 1.0, true);
        }
        self.still = Some(Still {
            steps: n,
            sig: now[n - 1],
        });
        self.pending.rest_copies += 1;
        self.pending.rest_fill += c.total();
    }

    fn freed(&mut self, tex: u32) {
        if self.pics.remove(&tex).is_some() {
            self.pending.frees += 1;
        }
    }
}

// ---- the painter: the model alone, or with the real renderer beside it ----

#[derive(Default)]
struct Log {
    model: Model,
    frames: Vec<Cost>,
    gl: Option<Renderer>,
    /// The candidate's renderer, on the same context (the comparison only).
    twin: Option<Renderer>,
    size: (u32, u32),
    draws: Option<Draws>,
    upload_ms: f64,
    /// The run's bounds: when it must stop, and the bytes its textures and targets may
    /// take; why it stopped, once it has (no frame is drawn from then on).
    deadline: Option<Instant>,
    budget: u64,
    stopped: Option<String>,
    /// The most its textures and targets took, bytes.
    peak: u64,
    /// The last frame's scene (the dump's).
    last: Option<Scene>,
}

struct Counter(Rc<RefCell<Log>>);

impl Painter for Counter {
    fn can_draw(&self) -> bool {
        true
    }

    fn import_set(&mut self, set: BufferSet) -> Result<(), String> {
        drop(set);
        Ok(())
    }

    fn drop_set(&mut self) {}

    fn render(&mut self, _: BufferId, scene: &mut Scene) -> Result<Rendered, String> {
        let mut log = self.0.borrow_mut();
        let mut cost = {
            let seen = log.model.seen(scene);
            log.model.frame(&seen)
        };
        log.last = Some(scene.clone());
        cost.upload_ms = std::mem::take(&mut log.upload_ms);
        let size = log.size;
        let mut cpu_ms = 1.0;
        log.bounds();
        if log.stopped.is_some() {
            // out of time or memory: the script runs on, nothing more is drawn or counted
            return Ok(Rendered {
                fence: fence().ok(),
                cpu_ms,
                gl_error: None,
                stats: FrameStats::default(),
            });
        }
        let log = &mut *log;
        match (log.draws, log.gl.as_mut(), log.twin.as_mut()) {
            (Some(Draws::Hashed), Some(gl), _) => {
                let px = gl.offscreen(scene, size)?;
                cost.hash = Some(pixels::hash(&px));
            }
            (Some(Draws::Compared), Some(gl), Some(twin)) => {
                let shipped = gl.offscreen(scene, size)?;
                let before = twin.turned();
                let candidate = twin.offscreen(scene, size)?;
                cost.diff = Some(pixels::differ(&shipped, &candidate, size.0));
                cost.turned = twin.turned() != before;
                if let Some(now) = scene.turn.as_ref().and_then(|t| t.now) {
                    let glass = scene.layers.get(now.pane).and_then(|l| {
                        l.shapes
                            .iter()
                            .find(|s| s.kind == crate::scene::Kind::Glass)
                    });
                    let pane = glass.map_or([0.0; 4], |g| [g.x, g.y, g.x + g.w, g.y + g.h]);
                    pixels::seen(now.s, pane, cost.turned, &shipped, &candidate);
                }
            }
            (Some(Draws::Timed), Some(gl), _) => {
                let t0 = Instant::now();
                let timed = gl.measure(std::slice::from_ref(scene), size)?;
                cost.measure_ms = t0.elapsed().as_secs_f64() * 1000.0;
                cost.paint_ms = cost.measure_ms;
                if let Some((gpu, _, cpu)) = timed.first() {
                    cost.gpu = Some(*gpu);
                    cost.paint_ms = *cpu;
                    cpu_ms = *cpu;
                }
            }
            (
                Some(Draws::Counted | Draws::Hashed | Draws::Compared | Draws::Timed) | None,
                _,
                _,
            ) => {}
        }
        log.frames.push(cost);
        Ok(Rendered {
            fence: fence().ok(),
            cpu_ms,
            gl_error: None,
            stats: FrameStats::default(),
        })
    }

    fn gpu_times(&mut self) -> Vec<GpuTime> {
        vec![GpuTime {
            total: 2.0,
            cpu: 0.0,
            passes: None,
        }]
    }

    fn upload(&mut self, tex: u32, image: &Image, prepared: &Prepared) -> Result<(), String> {
        let mut log = self.0.borrow_mut();
        log.model.uploaded(tex, image);
        if log.stopped.is_some() {
            return Ok(());
        }
        if let Some(gl) = log.gl.as_mut() {
            let t0 = Instant::now();
            gl.upload(tex, image, prepared)?;
            log.upload_ms += t0.elapsed().as_secs_f64() * 1000.0;
        }
        if let Some(twin) = log.twin.as_mut() {
            twin.upload(tex, image, prepared)?;
        }
        Ok(())
    }

    fn at_rest(&mut self, scene: &Scene) -> Result<(), String> {
        let mut log = self.0.borrow_mut();
        log.model.settle(scene);
        if log.stopped.is_some() {
            return Ok(());
        }
        // waited for: what the GPU draws at rest is in no frame's time (on the box the
        // next key comes a long while after); how long it took is said beside the frames
        let t0 = Instant::now();
        let log = &mut *log;
        if let Some(gl) = log.gl.as_mut() {
            gl.at_rest(scene)?;
            gl.wait_for_the_copy()?;
            if log.model.pending.rest_copies > 0 {
                log.model.pending.rest_ms += t0.elapsed().as_secs_f64() * 1000.0;
            }
        }
        if let Some(twin) = log.twin.as_mut() {
            twin.at_rest(scene)?;
            twin.wait_for_the_copy()?;
        }
        Ok(())
    }

    fn turn_ahead(&mut self, scene: &Scene) -> Result<bool, String> {
        let mut log = self.0.borrow_mut();
        let mut more = log.model.turn_ahead(scene);
        if log.stopped.is_some() {
            return Ok(more);
        }
        // waited for, as the copy made at rest is: in no frame's time
        if let Some(gl) = log.gl.as_mut() {
            more |= gl.turn_ahead(scene)?;
            gl.wait_for_the_turn()?;
        }
        if let Some(twin) = log.twin.as_mut() {
            more |= twin.turn_ahead(scene)?;
            twin.wait_for_the_turn()?;
        }
        Ok(more)
    }

    fn warm_more(&mut self) -> bool {
        let mut log = self.0.borrow_mut();
        let mut more = false;
        if let Some(gl) = log.gl.as_mut() {
            more |= gl.warm_more();
        }
        if let Some(twin) = log.twin.as_mut() {
            more |= twin.warm_more();
        }
        more
    }

    fn free(&mut self, tex: u32) {
        let mut log = self.0.borrow_mut();
        log.model.freed(tex);
        if let Some(gl) = log.gl.as_mut() {
            gl.free(tex);
        }
        if let Some(twin) = log.twin.as_mut() {
            twin.free(tex);
        }
    }
}

impl Log {
    /// The bytes the run's textures and targets take now: the pictures uploaded and each
    /// renderer's own targets (twice over in a comparison, which also holds two frames
    /// read back).
    fn bytes(&self) -> u64 {
        let pictures: u64 = self
            .model
            .pics
            .values()
            .map(|p| u64::from(p.0) * u64::from(p.1) * 4)
            .sum();
        let frame = u64::from(self.size.0) * u64::from(self.size.1) * 4;
        let one = |r: &Renderer| pictures + r.held_bytes() + frame;
        self.gl.as_ref().map_or(0, one) + self.twin.as_ref().map_or(0, one)
    }

    /// The run stopped where it is past its time or its memory.
    fn bounds(&mut self) {
        if self.stopped.is_some() {
            return;
        }
        let bytes = self.bytes();
        self.peak = self.peak.max(bytes);
        if self.deadline.is_some_and(|d| Instant::now() >= d) {
            self.stopped = Some("out of time (AUDIT_SECONDS)".to_string());
        } else if self.budget > 0 && bytes > self.budget {
            self.stopped = Some(format!(
                "out of memory: {} MB of textures and targets (AUDIT_MB)",
                bytes / (1024 * 1024)
            ));
        }
    }
}

// ---- the rig: the front as the loop drives it ----

const HZ60: Mode = Mode {
    width: 1920,
    height: 1080,
    millihertz: 60_000,
};
const PERIOD: Duration = Duration::from_micros(16_667);

/// What the real renderer does beside the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Draws {
    /// Nothing: the model alone (no GL).
    Counted,
    /// Each frame timed by pass.
    Timed,
    /// Each frame read back and hashed.
    Hashed,
    /// Each frame drawn twice, the shipped way and the setup's candidate's, both read back
    /// and compared.
    Compared,
}

/// How a rig is set up.
#[derive(Clone, Copy, Debug)]
struct Setup {
    draws: Draws,
    size: (u32, u32),
    /// The first-start wizard done (else it comes up).
    set_up: bool,
    transfer: Transfer,
    blur: bool,
    /// The frost, percent; none: the core's default (or `AUDIT_FROST`).
    frost: Option<i64>,
    /// The ways of drawing that are not shipped (`crate::candidate`): what is timed, or
    /// what a comparison sets against the shipped way.
    candidate: Candidate,
    /// The run's bounds: when it stops drawing, and the megabytes its textures and targets
    /// may take (0: no bound).
    deadline: Option<Instant>,
    megabytes: u64,
}

impl Setup {
    fn new(draws: Draws, size: (u32, u32)) -> Setup {
        Setup {
            draws,
            size,
            set_up: true,
            transfer: Transfer::Sdr,
            blur: true,
            frost: None,
            candidate: Candidate::default(),
            deadline: None,
            megabytes: 0,
        }
    }

    /// As the environment says, for a run on the box: `AUDIT_SIZE` (1080, 2160),
    /// `AUDIT_TRANSFER` (sdr, pq, hlg), `AUDIT_BLUR` (on, off), `AUDIT_FROST` (percent),
    /// `AUDIT_CANDIDATE` (`crate::candidate`), `AUDIT_SECONDS` (the run's time, 600 unless
    /// said) and `AUDIT_MB` (its textures' and targets' memory, 1024 unless said).
    fn from_env(draws: Draws) -> Result<Setup, String> {
        let var = |name: &str| std::env::var(name).unwrap_or_default();
        let number = |name: &str, or: u64| match var(name).as_str() {
            "" => Ok(or),
            v => v
                .parse::<u64>()
                .map_err(|_| format!("{name}={v}: a whole number")),
        };
        let size = match var("AUDIT_SIZE").as_str() {
            "" | "1080" => (1920, 1080),
            "2160" => (3840, 2160),
            v => return Err(format!("AUDIT_SIZE={v}: 1080 or 2160")),
        };
        let transfer = match var("AUDIT_TRANSFER").as_str() {
            "" | "sdr" => Transfer::Sdr,
            "pq" => Transfer::Pq,
            "hlg" => Transfer::Hlg,
            v => return Err(format!("AUDIT_TRANSFER={v}: sdr, pq or hlg")),
        };
        let blur = match var("AUDIT_BLUR").as_str() {
            "" | "on" => true,
            "off" => false,
            v => return Err(format!("AUDIT_BLUR={v}: on or off")),
        };
        let seconds = number("AUDIT_SECONDS", 600)?;
        Ok(Setup {
            size,
            transfer,
            blur,
            candidate: Candidate::parse(&var("AUDIT_CANDIDATE"))?,
            deadline: Some(Instant::now() + Duration::from_secs(seconds)),
            megabytes: number("AUDIT_MB", 1024)?,
            ..Setup::new(draws, size)
        })
    }

    /// What it is, in a line.
    fn describe(&self) -> String {
        format!(
            "{}x{}, {}, blur {}, frost {}",
            self.size.0,
            self.size.1,
            match self.transfer {
                Transfer::Sdr => "sdr",
                Transfer::Pq => "pq",
                Transfer::Hlg => "hlg",
            },
            if self.blur { "on" } else { "off" },
            self.frost
                .map(|f| f.to_string())
                .or_else(|| std::env::var("AUDIT_FROST").ok())
                .unwrap_or_else(|| "as the core has it".to_string()),
        )
    }
}

struct Rig {
    display: FakeDisplay,
    plane: Box<dyn Plane>,
    front: Front,
    log: Rc<RefCell<Log>>,
    core: FakeCore,
    /// The frames of each measured part, by its label, in order.
    parts: Vec<(String, Vec<Cost>)>,
}

impl Rig {
    fn new(setup: Setup) -> Result<Rig, String> {
        let Setup { size, set_up, .. } = setup;
        let gl = setup.draws != Draws::Counted;
        let fonts = Fonts::load().map_err(|e| e.to_string())?;
        let mut core = FakeCore::new();
        core.library_mut().add_versions_and_collections();
        let mut settings = core.settings();
        if set_up {
            for s in &mut settings.settings {
                if s.key.as_str() == tern_api::setup::SETUP_DONE {
                    s.value = Value::Switch(true);
                }
            }
        }
        // AUDIT_FROST=<percent>: the glass's frost, where the box's differs from the default
        let frost = setup.frost.or_else(|| {
            std::env::var("AUDIT_FROST")
                .ok()
                .and_then(|f| f.parse::<i64>().ok())
        });
        if !setup.blur {
            for s in &mut settings.settings {
                if s.key.as_str() == crate::frost::BLUR_KEY {
                    s.value = Value::Switch(false);
                }
            }
        }
        if let Some(f) = frost {
            for s in &mut settings.settings {
                if s.key.as_str() == crate::frost::KEY {
                    s.value = Value::Number(f);
                }
            }
        }
        let display = FakeDisplay::new(output(HZ60, setup.transfer));
        let plane: Box<dyn Plane> = Box::new(display.plane());
        let log = Rc::new(RefCell::new(Log {
            size,
            draws: Some(setup.draws),
            deadline: setup.deadline,
            budget: setup.megabytes * 1024 * 1024,
            ..Log::default()
        }));
        if gl {
            let (mut r, _) = Renderer::new(&fonts)?;
            if setup.draws == Draws::Compared {
                // the shipped way, and the candidate's beside it on the same context
                let mut twin = r.twin(&fonts)?;
                twin.make_frame_spares(size);
                twin.set_candidate(setup.candidate);
                log.borrow_mut().twin = Some(twin);
            } else {
                r.set_candidate(setup.candidate);
            }
            // as the buffers' import does
            r.make_frame_spares(size);
            log.borrow_mut().gl = Some(r);
        }
        let start = Start {
            roots: FakeCore::roots(),
            settings,
        };
        let front = Front::new(
            &start,
            Box::new(Counter(log.clone())),
            fonts,
            crate::clock::Clock::fixed(Some(20 * 3600 + 15 * 60)),
        );
        let mut r = Rig {
            display,
            plane,
            front,
            log,
            core,
            parts: Vec::new(),
        };
        // the hero's pick is random at each start: the same one in every run here
        r.front.home.set_seed(7);
        r.front.set_candidate(setup.candidate);
        // the scripts leave no time between a move's end and the next key but what the
        // rest's own work takes: the painter is told of a rest as the move ends (in the
        // program a moment later, `front::REST_AFTER`, which changes when the still
        // part's copy is made and no pixel; the frames over a file playing follow the
        // scripts' time)
        r.front.rest_at_once();
        // AUDIT_AHEAD=off: no picture is prepared before a frame wants it (what the program
        // did before it prepared them; in the program they always are)
        if std::env::var("AUDIT_AHEAD").as_deref() == Ok("off") {
            r.front.nothing_ahead();
        }
        r.next(Next::Plane(PlaneEvent::Ready));
        Ok(r)
    }

    /// Every picture in `keys` asked, decoded and uploaded before the script begins, and
    /// faded in: the script's frames then show each picture whole from the first frame
    /// that has it (`AUDIT_WARM`).
    fn warm(&mut self, keys: &[crate::scene::PicKey]) {
        self.front.pictures_mut().want_all(keys);
        for _ in 0..2000 {
            self.frame();
            if self.front.pictures_mut().settled() {
                break;
            }
        }
        self.wait(500);
    }

    fn now(&self) -> Duration {
        self.display.now()
    }

    /// The programs a frame had to make (`Renderer::made_late`), each with its frame's
    /// number, from the renderer's frame `from` on (1: its first).
    fn late(&self, from: u64) -> Vec<String> {
        let log = self.log.borrow();
        [log.gl.as_ref(), log.twin.as_ref()]
            .into_iter()
            .flatten()
            .flat_map(|r| r.made_late())
            .filter(|(_, frame)| *frame >= from)
            .map(|(name, frame)| format!("{name} (frame {frame})"))
            .collect()
    }

    /// The run's memory said (stdout), and whether it stopped at a bound in scenario
    /// `name`: the scenarios after it are then not run.
    fn note_bounds(&self, name: &str) -> bool {
        let log = self.log.borrow();
        if log.gl.is_some() {
            println!(
                "{name}: textures and targets {} MB at most",
                log.peak / (1024 * 1024)
            );
            // a program a frame had to make is compiled inside that frame: on the box a
            // tenth of a second. The first frame's are no move's (the output in HDR from
            // the start); any other is a program the warming missed
            let late = self.late(1);
            println!(
                "{name}: programs made by a frame: {}",
                if late.is_empty() {
                    "none".to_string()
                } else {
                    late.join(", ")
                }
            );
        }
        match &log.stopped {
            Some(why) => {
                println!("STOPPED in '{name}': {why}; what follows is what was drawn until then");
                true
            }
            None => false,
        }
    }

    fn next(&mut self, n: Next) {
        let now = self.now();
        self.front.on_next(n, now, &mut *self.plane);
    }

    fn turn(&mut self) {
        let now = self.now();
        if let Some(gpu) = self.plane.gpu() {
            while let Some(e) = gpu.next(Some(Duration::ZERO)) {
                self.front.on_gpu(e, now, gpu);
            }
        }
        let before = self.log.borrow().frames.len();
        let h0 = heap();
        let t0 = Instant::now();
        self.front.tick(now, &mut *self.plane);
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let h1 = heap();
        // the programs the painter makes at rest: on the box they take the first rest's
        // time, here none of a scenario's (its frames are the same with or without them)
        for _ in 0..32 {
            if !self.front.warming() {
                break;
            }
            self.front.tick(now, &mut *self.plane);
        }
        {
            let mut log = self.log.borrow_mut();
            if log.frames.len() > before
                && let Some(f) = log.frames.last_mut()
            {
                f.heap = (h1.0 - h0.0, h1.1 - h0.1);
                f.tick_ms = ms;
            }
        }
        for q in self.front.take_requests() {
            self.core.send(q);
        }
        for e in self.core.take_ready() {
            self.next(Next::Event(e));
        }
        let lines = self.front.take_lines();
        if std::env::var_os("AUDIT_WHERE").is_some() {
            for l in lines.iter().filter(|l| l.contains("FAILED")) {
                println!("  {l}");
            }
        }
    }

    fn frame(&mut self) {
        self.turn();
        self.display.advance(PERIOD);
        self.turn();
    }

    fn key(&mut self, key: Key) {
        self.next(Next::Event(CoreEvent::Input(InputEvent::Key(KeyEvent {
            key,
            state: KeyState::Pressed,
        }))));
    }

    fn events(&mut self, events: Vec<CoreEvent>) {
        for e in events {
            self.next(Next::Event(e));
        }
    }

    /// Frames until nothing moves and nothing waits: the painter told of the rest too,
    /// which comes a moment after the move (the box at rest; the scripts press no key
    /// sooner than that).
    fn rest(&mut self) {
        for _ in 0..400 {
            self.frame();
            if !self.front.busy() && !self.front.owes_rest() {
                break;
            }
        }
    }

    /// `ms` of refreshes, whatever happens in them.
    fn wait(&mut self, ms: u64) {
        let n = (ms * 1000).div_ceil(16_667);
        for _ in 0..n {
            self.frame();
        }
    }

    /// Keys pressed, each left to rest: getting somewhere, not measured.
    fn go(&mut self, keys: &[Key]) {
        for k in keys {
            self.key(*k);
            self.rest();
        }
    }

    /// The frames drawn while `f` runs, kept under `label`.
    fn part(&mut self, label: &str, f: impl FnOnce(&mut Rig)) {
        let from = self.log.borrow().frames.len();
        f(self);
        let frames = self.log.borrow().frames[from..].to_vec();
        if std::env::var_os("AUDIT_WHERE").is_some() {
            println!("  after '{label}': {}", self.where_());
        }
        self.parts.push((label.to_string(), frames));
    }

    /// A key and the frames until rest, measured.
    fn press(&mut self, label: &str, key: Key) {
        self.part(label, |r| {
            r.key(key);
            r.rest();
        });
    }

    fn where_(&self) -> String {
        let h = &self.front.home;
        format!(
            "tab {:?} focus {:?} overlay {} all {} show {} detail {} coll {} vers {} xdetail {} \
             wizard {} playing {}",
            h.tab,
            h.focus,
            h.overlay.is_some(),
            h.all.is_some(),
            h.show.is_some(),
            h.detail.is_some(),
            h.collection.is_some(),
            h.versions.is_some(),
            h.explore_detail.is_some(),
            h.wizard.is_some(),
            h.playing.is_some(),
        )
    }
}

// ---- the scenarios ----

type Scenario = (&'static str, fn(&mut Rig));

fn start(r: &mut Rig) {
    r.part("the first frames (rows answered, pictures uploaded)", |r| {
        r.rest();
        // the hero follows, its backdrop comes
        r.wait(600);
        r.rest();
    });
}

fn home(r: &mut Rig) {
    start(r);
    r.part("at rest: 2 s, nothing asked", |r| r.wait(2000));
    r.part("at rest: one redraw (as the clock's minute)", |r| {
        r.next(Next::Plane(PlaneEvent::Redraw));
        r.rest();
    });
    r.press("bar to the hero (Down)", Key::Down);
    r.press("hero to the first row (Down)", Key::Down);
    r.part("along a row: Right x6, each to rest", |r| {
        for _ in 0..6 {
            r.key(Key::Right);
            r.rest();
        }
    });
    r.part("along a row: Right x8 held (a key every 6 frames)", |r| {
        for _ in 0..8 {
            r.key(Key::Right);
            for _ in 0..6 {
                r.frame();
            }
        }
        r.rest();
    });
    r.part(
        "hero follows the tile (250 ms on): backdrop cross-fade",
        |r| {
            r.wait(400);
            r.rest();
        },
    );
    r.press("between rows (Down)", Key::Down);
    r.part("hero follows again", |r| {
        r.wait(400);
        r.rest();
    });
    r.press("between rows (Up)", Key::Up);
    r.part("back to the hero and the bar (Up, Up)", |r| {
        r.key(Key::Up);
        r.rest();
        r.key(Key::Up);
        r.rest();
        r.wait(400);
        r.rest();
    });
    r.part("tab change: Movies to TV (Right)", |r| {
        r.key(Key::Right);
        r.rest();
        r.wait(600);
        r.rest();
    });
    r.part("tab change: TV to Movies (Left)", |r| {
        r.key(Key::Left);
        r.rest();
        r.wait(600);
        r.rest();
    });
}

fn details(r: &mut Rig) {
    start(r);
    // the hero's Details
    r.go(&[Key::Down, Key::Right]);
    r.part("open Details from the hero (Select)", |r| {
        r.key(Key::Select);
        r.rest();
        r.wait(400);
        r.rest();
    });
    r.press("in Details: Right", Key::Right);
    r.press("in Details: Down", Key::Down);
    r.press("in Details: Up", Key::Up);
    r.part("close Details (Back)", |r| {
        r.key(Key::Back);
        r.rest();
    });
    // a tile's hero that slides in: a recently added film's own tile
    r.go(&[Key::Down]);
    let at = r.front.home.content[0]
        .rows
        .iter()
        .enumerate()
        .find(|(_, row)| row.which == tern_api::library::Row::RecentlyAdded)
        .and_then(|(n, row)| {
            // a collection's view cross-fades, as `collections` counts
            let film = |i: &tern_api::library::Item| {
                i.details.as_ref().is_none_or(|d| d.collection.is_none())
            };
            let col = row.items.iter().skip(row.lead).position(film)?;
            Some((n, row.lead + col))
        });
    if let Some((row, col)) = at {
        r.front.home.focus = crate::home::Focus::Row { row, col };
    }
    r.rest();
    r.wait(500);
    r.rest();
    r.part("open a tile's screen (Select): the slide", |r| {
        r.key(Key::Select);
        r.rest();
        r.wait(400);
        r.rest();
    });
    r.part("close it (Back)", |r| {
        r.key(Key::Back);
        r.rest();
    });
}

fn collection(r: &mut Rig) {
    use crate::home::Focus;
    use tern_api::library::fake::loft_item;
    start(r);
    let at = r.front.home.content[0]
        .rows
        .iter()
        .enumerate()
        .find_map(|(n, row)| {
            row.items
                .iter()
                .position(|i| i.id == loft_item())
                .map(|c| (n, c))
        });
    let Some((row, col)) = at else {
        return;
    };
    r.front.home.focus = Focus::Row { row, col };
    r.rest();
    r.part("open the collection's view (Select)", |r| {
        r.key(Key::Select);
        r.rest();
        r.wait(500);
        r.rest();
    });
    r.press("collection: Down to its row", Key::Down);
    r.part("collection: Right (its hero follows)", |r| {
        r.key(Key::Right);
        r.rest();
        r.wait(500);
        r.rest();
    });
    r.part(
        "collection: a film opened (Select) and closed (Back)",
        |r| {
            r.key(Key::Select);
            r.rest();
            r.key(Key::Back);
            r.rest();
        },
    );
    r.press("close the collection (Back)", Key::Back);
}

fn versions(r: &mut Rig) {
    use crate::home::{Focus, HeroButton};
    start(r);
    let bay = r.front.home.content[0]
        .rows
        .iter()
        .flat_map(|row| &row.items)
        .find(|i| i.versions().len() == 2)
        .cloned();
    let Some(bay) = bay else {
        return;
    };
    r.front.home.content[0].hero = Some(bay.id);
    r.front.home.focus = Focus::Hero(HeroButton::Details);
    r.rest();
    r.wait(500);
    r.rest();
    r.go(&[Key::Select, Key::Left]);
    r.part("versions unfold from Play (Select)", |r| {
        r.key(Key::Select);
        r.rest();
    });
    r.press("versions: Down", Key::Down);
    r.press("versions: Up", Key::Up);
    r.press("versions fold back (Back)", Key::Back);
}

fn show(r: &mut Rig) {
    use crate::home::Focus;
    start(r);
    r.go(&[Key::Right]);
    r.wait(600);
    r.rest();
    r.go(&[Key::Down, Key::Down]);
    let at = r.front.home.content[1]
        .rows
        .iter()
        .enumerate()
        .find(|(_, row)| row.which == tern_api::library::Row::RecentlyAdded)
        .map(|(n, row)| (n, row.lead));
    let Some((row, col)) = at else {
        return;
    };
    r.front.home.focus = Focus::Row { row, col };
    r.rest();
    r.part("open a show (Select): seasons and episodes", |r| {
        r.key(Key::Select);
        r.rest();
        r.wait(600);
        r.rest();
    });
    r.part("show: Down x4 through its episodes", |r| {
        for _ in 0..4 {
            r.key(Key::Down);
            r.rest();
        }
    });
    r.part("show: Up x4", |r| {
        for _ in 0..4 {
            r.key(Key::Up);
            r.rest();
        }
    });
    r.press("show: Left (the seasons)", Key::Left);
    r.press("show: Right", Key::Right);
    r.press("close the show (Back)", Key::Back);
}

/// The fake core's series in Continue, its hero: its own screen by Details, then its
/// episodes and back; and once it is all watched, waiting for its next episode (on the
/// rig's first of January 1970, a Thursday: "Next episode Sunday").
fn series(r: &mut Rig) {
    use crate::home::{Focus, HeroButton};
    use tern_api::library::{Awaited, Date, LibraryRequest, fake};
    start(r);
    r.go(&[Key::Right]);
    r.wait(600);
    r.rest();
    r.go(&[Key::Down, Key::Right]);
    let of_show = |r: &Rig| {
        let next = r.front.home.content[1].rows.first()?.items.first()?;
        (next.show == Some(fake::SHOW)).then_some(next.id)
    };
    let on_hero = |r: &mut Rig| {
        r.front.home.content[1].hero = of_show(r);
        r.front.home.focus = Focus::Hero(HeroButton::Details);
        r.rest();
        r.wait(500);
        r.rest();
    };
    on_hero(r);
    r.part("open a series' Details from the hero (Select)", |r| {
        r.key(Key::Select);
        r.rest();
        r.wait(400);
        r.rest();
    });
    r.press("a series' Details: Right (Episodes)", Key::Right);
    r.part("its episodes (Select) and back (Back)", |r| {
        r.key(Key::Select);
        r.rest();
        r.key(Key::Back);
        r.rest();
    });
    r.press("close a series' Details (Back)", Key::Back);
    r.core.library_mut().set_awaited(Some(Awaited {
        season: 1,
        episode: 9,
        name: None,
        date: Date {
            year: 1970,
            month: 1,
            day: 4,
        },
        at: None,
    }));
    r.core
        .send(tern_api::Request::Library(LibraryRequest::SetWatched {
            item: fake::show_item(),
            watched: true,
        }));
    r.rest();
    on_hero(r);
    r.part("a series that waits: its hero, one redraw", |r| {
        r.next(Next::Plane(PlaneEvent::Redraw));
        r.rest();
    });
    r.press("a series that waits: its tile (Down)", Key::Down);
}

fn explore(r: &mut Rig) {
    start(r);
    r.part("tab change: to Explore (Right, Right)", |r| {
        r.key(Key::Right);
        r.key(Key::Right);
        r.rest();
        r.wait(600);
        r.rest();
    });
    r.press("Explore: Down (the switch)", Key::Down);
    r.press("Explore: Down (the hero)", Key::Down);
    r.press("Explore: Down (the first row)", Key::Down);
    r.part("Explore: along a row, Right x6", |r| {
        for _ in 0..6 {
            r.key(Key::Right);
            r.rest();
        }
    });
    r.part("Explore: its hero follows", |r| {
        r.wait(500);
        r.rest();
    });
    r.press("Explore: Down to the next row", Key::Down);
    r.part("Explore: a title opened (Select)", |r| {
        r.key(Key::Select);
        r.rest();
        r.wait(400);
        r.rest();
    });
    r.press("Explore: the title closed (Back)", Key::Back);
    // the same from Popular, where the page stands at its top, as Movies' does
    r.go(&[Key::Up, Key::Up]);
    r.wait(500);
    r.rest();
    r.part("Explore: a title opened from Popular (Select)", |r| {
        r.key(Key::Select);
        r.rest();
        r.wait(400);
        r.rest();
    });
    r.press("Explore: that title closed (Back)", Key::Back);
}

fn all(r: &mut Rig) {
    start(r);
    r.go(&[Key::Up]);
    r.part("the full list opens (Select on Movies)", |r| {
        r.key(Key::Select);
        r.rest();
        r.wait(600);
        r.rest();
    });
    r.part("the grid: Down x5", |r| {
        for _ in 0..5 {
            r.key(Key::Down);
            r.rest();
        }
    });
    r.part("the grid: Down x8 held (a key every 6 frames)", |r| {
        for _ in 0..8 {
            r.key(Key::Down);
            for _ in 0..6 {
                r.frame();
            }
        }
        r.rest();
    });
    r.part("the grid: Right x3", |r| {
        for _ in 0..3 {
            r.key(Key::Right);
            r.rest();
        }
    });
    // the last film's row ends there: Right went onto the scroll bar
    if r.front.home.bar_on().is_some() {
        r.press("the grid: off its scroll bar (Left)", Key::Left);
    }
    r.press("the full list closes (Back)", Key::Back);
}

/// The full list's scroll bar: reached, paged down and up, left.
fn scroll_bar(r: &mut Rig) {
    start(r);
    r.go(&[Key::Up]);
    r.key(Key::Select);
    r.rest();
    r.wait(600);
    r.rest();
    r.go(&[Key::Right; 6]);
    r.press("onto the bar (Right)", Key::Right);
    r.part("the bar: Down x5, each to rest", |r| {
        for _ in 0..5 {
            r.key(Key::Down);
            r.rest();
        }
    });
    r.part("the bar: Up x8 held (a key every 6 frames)", |r| {
        for _ in 0..8 {
            r.key(Key::Up);
            for _ in 0..6 {
                r.frame();
            }
        }
        r.rest();
    });
    r.press("off the bar (Left)", Key::Left);
}

fn search(r: &mut Rig) {
    start(r);
    r.go(&[Key::Up, Key::Left]);
    r.part("Search opens (Select)", |r| {
        r.key(Key::Select);
        r.rest();
    });
    r.part("the keyboard: Down, Right, Right, Left, Up", |r| {
        for k in [Key::Down, Key::Right, Key::Right, Key::Left, Key::Up] {
            r.key(k);
            r.rest();
        }
    });
    r.part("typing: Select x3 (a search each)", |r| {
        for k in [Key::Select, Key::Right, Key::Select, Key::Down, Key::Select] {
            r.key(k);
            r.rest();
        }
        r.wait(500);
        r.rest();
    });
    r.press("Search closes (Back)", Key::Back);
}

fn settings(r: &mut Rig) {
    start(r);
    r.go(&[Key::Up, Key::Right, Key::Right, Key::Right]);
    r.part("Settings opens (Select)", |r| {
        r.key(Key::Select);
        r.rest();
    });
    r.part("sections: Down x4", |r| {
        for _ in 0..4 {
            r.key(Key::Down);
            r.rest();
        }
    });
    r.press("into the rows (Right)", Key::Right);
    r.part("rows: Down x6", |r| {
        for _ in 0..6 {
            r.key(Key::Down);
            r.rest();
        }
    });
    r.part("rows: Down x8 held (a key every 6 frames)", |r| {
        for _ in 0..8 {
            r.key(Key::Down);
            for _ in 0..6 {
                r.frame();
            }
        }
        r.rest();
    });
    r.part("a row's choice opened (Select) and closed (Back)", |r| {
        r.key(Key::Select);
        r.rest();
        r.key(Key::Back);
        r.rest();
    });
    r.part("Settings closes (Back)", |r| {
        for _ in 0..3 {
            if r.front.home.overlay.is_some() {
                r.key(Key::Back);
                r.rest();
            }
        }
    });
    r.go(&[Key::Right]);
    r.part("the Power menu opens (Select)", |r| {
        r.key(Key::Select);
        r.rest();
    });
    r.press("Power: Down", Key::Down);
    r.press("Power closes (Back)", Key::Back);
}

fn wizard(r: &mut Rig) {
    r.part("the wizard's first frames", |r| r.rest());
    r.press("wizard: Select (Welcome on)", Key::Select);
    r.press("wizard: Down", Key::Down);
    r.press("wizard: Up", Key::Up);
    r.part("wizard: Right, Select (the TV's way)", |r| {
        r.key(Key::Right);
        r.rest();
        r.key(Key::Select);
        r.rest();
    });
    r.part("wizard: Down x3", |r| {
        for _ in 0..3 {
            r.key(Key::Down);
            r.rest();
        }
    });
    r.press("wizard: Select", Key::Select);
    r.press("wizard: Back", Key::Back);
    // from the TV's first part back to the choice: Settings' pane goes as the wizard's
    // comes, both drawn (the same turn as on to SSH from the TV's last part)
    r.press("wizard: Back from the TV (to the choice)", Key::Back);
}

fn player(r: &mut Rig) {
    start(r);
    r.go(&[Key::Down]);
    r.part("Play chosen: Home leaves", |r| {
        r.key(Key::Select);
        r.turn();
        r.turn();
        let e = r.core.started();
        r.events(e);
        r.rest();
    });
    r.part("the overlay over video: OK brings it up", |r| {
        r.wait(6000);
        r.key(Key::Select);
        r.rest();
    });
    r.part("the overlay: Down, Right, Left", |r| {
        for k in [Key::Down, Key::Right, Key::Left] {
            r.key(k);
            r.rest();
        }
    });
    r.part("the overlay: 2 s of playback under it", |r| {
        for _ in 0..8 {
            let e = r.core.advance(Duration::from_millis(250));
            r.events(e);
            r.wait(250);
        }
    });
    r.part("the overlay goes (6 s)", |r| r.wait(6000));
    r.part("a skip's thin bar (Right, with the overlay off)", |r| {
        r.key(Key::Right);
        r.rest();
        r.wait(3000);
    });
    r.part("stop (Back, Back): Home again", |r| {
        r.key(Key::Back);
        r.turn();
        r.turn();
        r.key(Key::Back);
        r.turn();
        r.turn();
        let e = r.core.finished();
        r.events(e);
        r.rest();
        r.wait(600);
        r.rest();
    });
}

/// The film played with the chapters of the fake's other one, ten minutes apart: their marks on
/// both seek bars, and no frame more than without them.
fn chapters(r: &mut Rig) {
    start(r);
    r.go(&[Key::Down, Key::Select]);
    let mut events = r.core.started();
    for e in &mut events {
        if let CoreEvent::Playback(tern_api::playback::PlaybackEvent::Media { media, .. }) = e {
            media.chapters = tern_api::playback::fake::sample_media("Film 2160p.mkv").chapters;
        }
    }
    r.events(events);
    r.rest();
    r.part("chapters: the overlay, the film playing on (Info)", |r| {
        r.wait(6000);
        r.key(Key::Info);
        r.rest();
    });
    r.part("chapters: 2 s of playback under it", |r| {
        for _ in 0..8 {
            let e = r.core.advance(Duration::from_millis(250));
            r.events(e);
            r.wait(250);
        }
    });
    r.wait(6000);
    r.part("chapters: a skip's thin bar (fast forward x3)", |r| {
        for _ in 0..3 {
            r.key(Key::FastForward);
            r.rest();
        }
        r.wait(3000);
    });
}

fn notice(r: &mut Rig) {
    use tern_api::library::{Arrival, ItemId, Kind as LibKind, LibraryEvent};
    start(r);
    r.part("an arrival's notice comes, stays and goes", |r| {
        r.events(vec![CoreEvent::Library(LibraryEvent::Arrived {
            arrival: Arrival {
                kind: LibKind::Films,
                tmdb_id: 1,
                title: "A film that arrived".to_string(),
                year: Some(2020),
                episode: None,
                count: 1,
                item: ItemId(1),
                requested: true,
            },
        })]);
        r.rest();
        r.wait(12_000);
        r.rest();
    });
}

const SCENARIOS: [Scenario; 14] = [
    ("Home: rest, rows, hero, tabs", home),
    ("Details: open, move, close; a tile's slide", details),
    ("A collection's view", collection),
    ("A film's versions", versions),
    ("A show: seasons and episodes", show),
    ("A series: its own screen, and waiting", series),
    ("Explore", explore),
    ("A shelf's full list (the grid)", all),
    ("Search and its keyboard", search),
    ("Settings and the Power menu", settings),
    ("The player's overlay over video", player),
    ("The player's overlay: a film with chapters", chapters),
    ("The arrival notice", notice),
    ("A list's scroll bar", scroll_bar),
];

// ---- the tables ----

fn mean(v: impl Iterator<Item = f64>) -> f64 {
    let v: Vec<f64> = v.collect();
    if v.is_empty() {
        0.0
    } else {
        v.iter().sum::<f64>() / v.len() as f64
    }
}

fn most(v: impl Iterator<Item = f64>) -> f64 {
    v.fold(0.0, f64::max)
}

fn median(v: impl Iterator<Item = f64>) -> f64 {
    let mut v: Vec<f64> = v.collect();
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

const KINDS: [&str; 15] = [
    "plain",
    "background",
    "pic-plain",
    "pic-round",
    "glass-flat",
    "glass-rim",
    "glass-still",
    "shadow",
    "fill",
    "art",
    "progress",
    "rating",
    "glyphs",
    "down",
    "up",
];

fn counts_table(name: &str, parts: &[(String, Vec<Cost>)]) -> String {
    use std::fmt::Write;
    let mut o = String::new();
    let _ = writeln!(o, "\n### {name}\n");
    let _ = writeln!(
        o,
        "Per part: frames drawn; then per frame, mean / worst. Fill in screens (1 = 1920x1080 \
         pixels shaded once). jobs = render targets drawn into; mips = glGenerateMipmap calls. \
         split: the draws and program changes there would be with a program for each group \
         of shape kinds (flat, picture, glass, rating), the painter's order kept.\n"
    );
    let _ = writeln!(
        o,
        "| part | frames | fill all | ground | captures | still | frame | hidden | black sheet | sheets | tex reads | jobs | mips | draws | prog sw | vbo | vtx kB | unif kB | up n | up MB | heap n | heap kB | shapes | glyphs | draws, split | prog sw, split |"
    );
    let _ = writeln!(
        o,
        "|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|"
    );
    for (label, f) in parts {
        if f.is_empty() {
            let _ = writeln!(
                o,
                "| {label} | 0 | | | | | | | | | | | | | | | | | | | | | | | | |"
            );
            continue;
        }
        let mm = |g: &dyn Fn(&Cost) -> f64, p: usize| {
            format!(
                "{:.*} / {:.*}",
                p,
                mean(f.iter().map(g)),
                p,
                most(f.iter().map(g))
            )
        };
        let _ = writeln!(
            o,
            "| {label} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            f.len(),
            mm(&|c| c.total(), 2),
            mm(&|c| c.pass("ground"), 2),
            mm(&|c| c.pass("captures"), 2),
            mm(&|c| c.pass("still"), 2),
            mm(&|c| c.pass("frame"), 2),
            mm(&|c| c.hidden_total(), 2),
            mm(&|c| c.generated, 2),
            mm(&|c| f64::from(c.sheets), 1),
            mm(&|c| c.samples(), 2),
            mm(&|c| f64::from(c.jobs), 1),
            mm(&|c| f64::from(c.mips), 1),
            mm(&|c| f64::from(c.draws), 0),
            mm(&|c| f64::from(c.switches), 0),
            mm(&|c| f64::from(c.vbos), 0),
            mm(&|c| c.vertex_bytes as f64 / 1024.0, 1),
            mm(&|c| c.uniform_bytes as f64 / 1024.0, 1),
            mm(&|c| f64::from(c.uploads), 2),
            mm(&|c| c.tex_bytes as f64 / 1048576.0, 2),
            mm(&|c| c.heap.0 as f64, 0),
            mm(&|c| c.heap.1 as f64 / 1024.0, 0),
            mm(&|c| f64::from(c.shapes), 0),
            mm(&|c| f64::from(c.glyphs), 0),
            mm(&|c| f64::from(c.split_draws), 0),
            mm(&|c| f64::from(c.split_switches), 0),
        );
    }
    let _ = writeln!(o, "\nFill by shader, mean screens a frame (all passes):\n");
    let _ = write!(o, "| part |");
    for k in KINDS {
        let _ = write!(o, " {k} |");
    }
    let _ = writeln!(o, " hidden: by kind |");
    let _ = write!(o, "|---|");
    for _ in KINDS {
        let _ = write!(o, "---|");
    }
    let _ = writeln!(o, "---|");
    for (label, f) in parts {
        if f.is_empty() {
            continue;
        }
        let _ = write!(o, "| {label} |");
        for k in KINDS {
            let _ = write!(o, " {:.3} |", mean(f.iter().map(|c| c.kind(k))));
        }
        let mut hid: BTreeMap<&str, f64> = BTreeMap::new();
        for c in f {
            for (k, v) in &c.hidden {
                *hid.entry(k).or_default() += v / f.len() as f64;
            }
        }
        let hid: Vec<String> = hid
            .iter()
            .filter(|(_, v)| **v >= 0.005)
            .map(|(k, v)| format!("{k} {v:.2}"))
            .collect();
        let _ = writeln!(o, " {} |", hid.join(", "));
    }
    // the frames that stand out
    let _ = writeln!(
        o,
        "\nFrames dearer than their neighbours (fill over 1.5x the part's median, or an upload, \
         a plate, a still copy made, a target allocated):\n"
    );
    let _ = writeln!(
        o,
        "| part | frame | fill (median) | captures (screens) | plates | mixed | still | jobs | mips | uploads (MB, largest) | shadows | allocs | frees |"
    );
    let _ = writeln!(o, "|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    for (label, f) in parts {
        let med = median(f.iter().map(Cost::total));
        let odd: Vec<(usize, &Cost)> = f
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                c.total() > 1.5 * med
                    || c.uploads > 0
                    || c.plates > 0
                    || c.still == "make"
                    || c.allocs > 0
            })
            .collect();
        let n = odd.len();
        for (shown, (i, c)) in odd.into_iter().enumerate() {
            if shown >= 6 {
                let _ = writeln!(
                    o,
                    "| {label} | ... {} more | | | | | | | | | | | |",
                    n - shown
                );
                break;
            }
            let _ = writeln!(
                o,
                "| {label} | {} of {} | {:.2} ({:.2}) | {} ({:.2}) | {} | {} | {} | {} | {} | {} ({:.2}, {:.2}) | {} | {} | {} |",
                i + 1,
                f.len(),
                c.total(),
                med,
                c.captures,
                c.capture_screens,
                c.plates,
                c.mixed,
                c.still,
                c.jobs,
                c.mips,
                c.uploads,
                c.tex_bytes as f64 / 1048576.0,
                c.tex_largest as f64 / 1048576.0,
                c.shadows,
                c.allocs,
                c.frees,
            );
        }
    }
    o
}

/// Per part: how often captures and the cross-fade's plate are made again, and why.
fn captures_table(name: &str, parts: &[(String, Vec<Cost>)]) -> String {
    use std::fmt::Write;
    let mut o = String::new();
    let _ = writeln!(o, "\n### {name}: captures and plates made again\n");
    let _ = writeln!(
        o,
        "| part | frames | with a capture | captures a frame | capture screens a frame | opaque regional passes a frame | with the mixed plate | plates made | as a pane's turn | pictures of a turn blurred at rest before a frame (n, screens of fill) | why (frames) |"
    );
    let _ = writeln!(o, "|---|---|---|---|---|---|---|---|---|---|---|");
    for (label, f) in parts {
        if f.is_empty() {
            continue;
        }
        let with = f.iter().filter(|c| c.captures > 0).count();
        let mixed = f.iter().filter(|c| c.mixed > 0).count();
        let plates: u32 = f.iter().map(|c| c.plates).sum();
        let mut why: BTreeMap<&str, u32> = BTreeMap::new();
        for c in f {
            for w in &c.causes {
                *why.entry(w.as_str()).or_default() += 1;
            }
        }
        let mut why: Vec<(&str, u32)> = why.into_iter().collect();
        why.sort_by_key(|a| std::cmp::Reverse(a.1));
        let why: Vec<String> = why
            .iter()
            .take(5)
            .map(|(w, n)| format!("{w} ({n})"))
            .collect();
        let _ = writeln!(
            o,
            "| {label} | {} | {} | {:.2} | {:.3} | {:.2} | {} | {} | {} | {}, {:.2} | {} |",
            f.len(),
            with,
            mean(f.iter().map(|c| f64::from(c.captures))),
            mean(f.iter().map(|c| c.capture_screens)),
            mean(f.iter().map(|c| f64::from(c.regional))),
            mixed,
            plates,
            f.iter().filter(|c| c.turned).count(),
            f.iter().map(|c| c.turn_made).sum::<u32>(),
            f.iter().map(|c| c.turn_fill).sum::<f64>(),
            why.join("<br>"),
        );
    }
    o
}

/// A 60 Hz period, and what a frame's GPU time is aimed under so the pacing has room, ms.
const PERIOD_MS: f64 = 16.7;
const AIM_MS: f64 = 13.0;

/// How many of the GPU times (ms a frame) are over the period, and over the aim.
fn over(gpu: impl Iterator<Item = f64>) -> (usize, usize) {
    gpu.fold((0, 0), |(period, aim), ms| {
        (
            period + usize::from(ms > PERIOD_MS),
            aim + usize::from(ms > AIM_MS),
        )
    })
}

fn timings_table(name: &str, parts: &[(String, Vec<Cost>)]) -> String {
    use std::fmt::Write;
    let mut o = String::new();
    let _ = writeln!(o, "\n### {name}\n");
    let _ = writeln!(
        o,
        "| part | frames | gpu ground | gpu captures | gpu frame | gpu all | cpu paint | cpu uploads | cpu front (scene, springs, compare) | frames over 16.7 ms gpu | frames over 13 ms gpu | copies made at rest before a frame of the part (n, ms mean / worst, in no frame's time) |"
    );
    let _ = writeln!(o, "|---|---|---|---|---|---|---|---|---|---|---|---|");
    for (label, f) in parts {
        if f.is_empty() {
            continue;
        }
        let mm = |g: &dyn Fn(&Cost) -> f64| {
            format!(
                "{:.3} / {:.3}",
                mean(f.iter().map(g)),
                most(f.iter().map(g))
            )
        };
        let p = |c: &Cost, w: usize| {
            c.gpu.and_then(|g| g.passes).map_or(f64::NAN, |p| match w {
                0 => p.ground,
                1 => p.captures,
                _ => p.frame,
            })
        };
        let (over_period, over_aim) = over(f.iter().filter_map(|c| c.gpu).map(|g| g.total));
        let rests: Vec<f64> = f
            .iter()
            .filter(|c| c.rest_copies > 0)
            .map(|c| c.rest_ms)
            .collect();
        let rests = if rests.is_empty() {
            "0".to_string()
        } else {
            format!(
                "{}, {:.3} / {:.3}",
                rests.len(),
                mean(rests.iter().copied()),
                most(rests.iter().copied())
            )
        };
        let _ = writeln!(
            o,
            "| {label} | {} | {} | {} | {} | {} | {} | {} | {} | {over_period} | {over_aim} | {rests} |",
            f.len(),
            mm(&|c| p(c, 0)),
            mm(&|c| p(c, 1)),
            mm(&|c| p(c, 2)),
            mm(&|c| c.gpu.map_or(f64::NAN, |g| g.total)),
            mm(&|c| c.paint_ms),
            mm(&|c| c.upload_ms),
            mm(&|c| (c.tick_ms - c.measure_ms - c.upload_ms).max(0.0)),
        );
    }
    o
}

/// A scenario's parts: each one's label and its frames' costs.
type Parts = Vec<(String, Vec<Cost>)>;

const WIZARD: &str = "The setup wizard";

/// The scenarios run under `setup`: those whose name holds one of `which` (all when it is
/// empty) and `AUDIT_ONLY`'s substring.
fn run(setup: Setup, which: &[&str]) -> Result<Vec<(&'static str, Parts)>, String> {
    let mut out = Vec::new();
    let only = std::env::var("AUDIT_ONLY").unwrap_or_default();
    let wanted = |name: &str| {
        name.contains(only.as_str()) && (which.is_empty() || which.iter().any(|w| name.contains(w)))
    };
    for (name, f) in SCENARIOS {
        if !wanted(name) {
            continue;
        }
        let mut r = Rig::new(setup)?;
        // AUDIT_WARM=1: the scenario is gone through once without drawing, with nothing
        // prepared ahead, for the pictures its frames want; they are all there before it
        // is gone through for the record. Its frames then tell nothing of when a picture
        // comes: only of what is drawn once it is there
        if std::env::var_os("AUDIT_WARM").is_some() {
            let mut scout = Rig::new(Setup {
                draws: Draws::Counted,
                deadline: None,
                megabytes: 0,
                ..setup
            })?;
            scout.front.nothing_ahead();
            f(&mut scout);
            r.warm(&scout.front.pictures_mut().keys());
        }
        f(&mut r);
        if std::env::var_os("AUDIT_WHERE").is_some() {
            println!("{name}: ends at {}", r.where_());
        }
        out.push((name, std::mem::take(&mut r.parts)));
        if r.note_bounds(name) {
            return Ok(out);
        }
        warmed(&r, name)?;
    }
    if wanted(WIZARD) {
        let mut r = Rig::new(Setup {
            set_up: false,
            ..setup
        })?;
        wizard(&mut r);
        out.push((WIZARD, std::mem::take(&mut r.parts)));
        if !r.note_bounds(WIZARD) {
            warmed(&r, WIZARD)?;
        }
    }
    Ok(out)
}

/// No frame after a renderer's first made a program: each was made with the renderer or at
/// rest (`Painter::warm_more`), before a moving frame needed it.
fn warmed(r: &Rig, name: &str) -> Result<(), String> {
    let late = r.late(2);
    if late.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{name}: programs made by a frame after the first: {}",
            late.join(", ")
        ))
    }
}

/// The parts drawn while the UI starts (the rows answered, the pictures uploaded, the
/// wizard's first frames): what they cost is no move's, so they are kept out of the row for
/// every frame.
const START_UP: [&str; 2] = ["the first frames", "the wizard's first frames"];

fn start_up(label: &str) -> bool {
    START_UP.iter().any(|s| label.starts_with(s))
}

/// Every scenario's frames in two: those of its moves, and those of its start.
fn every(all: &[(&'static str, Parts)]) -> (Vec<Cost>, Vec<Cost>) {
    let (mut moves, mut start) = (Vec::new(), Vec::new());
    for (label, frames) in all.iter().flat_map(|(_, parts)| parts.iter()) {
        if start_up(label) {
            start.extend(frames.iter().cloned());
        } else {
            moves.extend(frames.iter().cloned());
        }
    }
    (moves, start)
}

/// The rows of "All scenarios".
fn every_rows(all: &[(&'static str, Parts)]) -> Parts {
    let (moves, start) = every(all);
    vec![
        ("every frame but the start's".to_string(), moves),
        (
            "the start's frames (not in the row above)".to_string(),
            start,
        ),
    ]
}

/// Settings' turn as the counts have it is as it is drawn: from two pictures blurred at the
/// rest before it, a quarter less of fill than a frame drawn whole.
#[test]
fn the_counts_have_settings_turn_drawn_from_what_was_blurred_once() {
    let settings = |blur: bool| {
        let setup = Setup {
            blur,
            ..Setup::new(Draws::Counted, (1920, 1080))
        };
        run(setup, &["Settings"]).expect("the scenario").remove(0).1
    };
    let now = settings(true);
    let part = |label: &str| -> &[Cost] {
        let found = now.iter().find(|(l, _)| l == label);
        &found.expect("the part").1
    };
    let opening = part("Settings opens (Select)");
    let closing = part("Settings closes (Back)");
    // Settings at rest, the frame after the turn's last: drawn whole
    let whole = opening.last().map_or(0.0, Cost::total);
    for (frames, way) in [(opening, "opens"), (closing, "closes")] {
        let (last, turn) = frames.split_last().expect("frames");
        assert!(turn.len() > 10, "{way}");
        assert!(!last.turned && last.still != "turn", "{way}");
        for c in turn {
            assert!(c.turned && c.still == "turn", "{way}");
            assert!(c.total() < 0.75 * whole, "{way}: {}", c.total());
        }
    }
    // the two pictures made before the way in, which hold for the way back
    let made = |f: &[Cost]| -> Vec<u32> { f.iter().map(|c| c.turn_made).collect() };
    assert_eq!((made(opening)[0], opening[0].turn_fill > 0.0), (2, true));
    assert_eq!(made(&opening[1..]).iter().sum::<u32>(), 0);
    assert_eq!(made(closing).iter().sum::<u32>(), 0);
    // with the blur off: every frame drawn whole, nothing made ahead
    for (label, frames) in &settings(false) {
        let any = frames.iter().any(|c| c.turned || c.turn_made > 0);
        assert!(!any, "{label}");
    }
}

#[test]
fn the_timings_count_the_frames_over_the_period_and_keep_the_start_apart() {
    let frame = |ms: f64| Cost {
        gpu: Some(GpuTime {
            total: ms,
            cpu: 0.0,
            passes: None,
        }),
        ..Cost::default()
    };
    let part = |label: &str, ms: &[f64]| -> (String, Vec<Cost>) {
        (label.to_string(), ms.iter().map(|m| frame(*m)).collect())
    };
    // over 16.7 and over 13, each frame once; one without a time counts in neither
    assert_eq!(
        over([10.0, 13.0, 13.1, 16.7, 16.8, 30.0].into_iter()),
        (2, 4)
    );
    let mut moves = part("Settings opens (Select)", &[12.0, 14.0, 17.0, 20.0]);
    moves.1.push(Cost::default());
    // a copy made at rest before a part's first frame: said, and in no frame's time
    let mut after = part("into the rows (Right)", &[6.0, 6.0]);
    after.1[0].rest_copies = 1;
    after.1[0].rest_ms = 11.5;
    let table = timings_table("Settings", std::slice::from_ref(&after));
    assert!(table.contains("| 0 | 0 | 1, 11.500 / 11.500 |"), "{table}");
    let table = timings_table("Settings", std::slice::from_ref(&moves));
    let row = table
        .lines()
        .find(|l| l.starts_with("| Settings opens"))
        .expect("the part's row");
    assert!(row.ends_with("| 2 | 3 | 0 |"), "{row}");
    assert!(table.contains("| frames over 16.7 ms gpu | frames over 13 ms gpu | copies made"));
    // the columns there were are still there, in their order
    assert!(table.contains(
        "| part | frames | gpu ground | gpu captures | gpu frame | gpu all | cpu paint | cpu \
         uploads | cpu front (scene, springs, compare) |"
    ));
    // the start's frames are not among every frame's
    let all = vec![
        (
            "Home",
            vec![
                part(
                    "the first frames (rows answered, pictures uploaded)",
                    &[90.0, 40.0],
                ),
                moves.clone(),
            ],
        ),
        (
            WIZARD,
            vec![
                part("the wizard's first frames", &[120.0]),
                part("wizard: Select", &[5.0]),
            ],
        ),
    ];
    let rows = every_rows(&all);
    assert_eq!(rows[0].1.len(), 6);
    assert_eq!(rows[1].1.len(), 3);
    assert!(
        rows[0]
            .1
            .iter()
            .all(|c| c.gpu.is_none_or(|g| g.total < 30.0))
    );
    let table = timings_table("All scenarios", &rows);
    assert!(
        table.contains("| every frame but the start's | 6 |"),
        "{table}"
    );
    assert!(table.contains("| the start's frames (not in the row above) | 3 |"));
    // every scenario's first part is one of the start's
    assert!(start_up(
        "the first frames (rows answered, pictures uploaded)"
    ));
    assert!(start_up("the wizard's first frames"));
    assert!(!start_up("hero to the first row (Down)"));
}

/// The deterministic counts: `tools/tern/cargo.sh test -q -p tern-home-ui audit::counts --
/// --ignored --nocapture`.
#[test]
#[ignore = "the audit's tables: run by name"]
fn counts() {
    let all = run(Setup::new(Draws::Counted, (1920, 1080)), &[]).expect("the scenarios");
    for (name, parts) in &all {
        println!("{}", counts_table(name, parts));
        println!("{}", captures_table(name, parts));
    }
    // what putting independent captures through the blur's targets together would save
    let frames: Vec<&Cost> = all
        .iter()
        .flat_map(|(_, parts)| parts.iter().flat_map(|p| p.1.iter()))
        .collect();
    let sum = |g: &dyn Fn(&Cost) -> u32| frames.iter().map(|c| u64::from(g(c))).sum::<u64>();
    println!(
        "\ncaptures together: {} frames, {} jobs, {} captures made, {} frames with two or more; \
         {} jobs fewer were captures that neither sample nor overlap one another put through \
         the blur's targets together",
        frames.len(),
        sum(&|c| c.jobs),
        sum(&|c| c.made),
        frames.iter().filter(|c| c.made >= 2).count(),
        sum(&|c| c.together_saved),
    );
}

/// A run that could not be made: said on stdout, and the test fails.
fn failed(what: &str, e: &str) -> ! {
    println!("AUDIT FAILED: {what}: {e}");
    panic!("the audit failed (its reason is on stdout)");
}

/// What the run was made on, and the most memory the process held (the kernel's count).
fn footer(began: Instant) {
    let peak = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("VmHWM:").map(|v| v.trim().to_string()))
        })
        .unwrap_or_else(|| "unknown".to_string());
    println!(
        "\ndone in {:.0} s; the process's resident memory at most {peak}",
        began.elapsed().as_secs_f64()
    );
}

/// The renderer's own words about the GPU it is on (the first is the driver's name).
fn gpu_line() -> String {
    let made = Fonts::load()
        .map_err(|e| e.to_string())
        .and_then(|f| Renderer::new(&f));
    match made {
        Ok((_, lines)) => lines.into_iter().next().unwrap_or_default(),
        Err(e) => format!("no renderer: {e}"),
    }
}

/// The timings, on the GPU of the machine it runs on: each scenario's parts, ms a frame,
/// mean / worst, the GPU's time by pass (timer queries) and the CPU's. On the build machine:
/// `tools/tern/cargo.sh test --release -q -p tern-home-ui audit::timings -- --ignored
/// --nocapture --test-threads=1` (its numbers are NOT the Pi's). On the box the test binary
/// itself is run, with the same arguments after its name (docs/workflows/build.md, "The audit
/// tool"); it opens no display and no file, takes the GPU through EGL's surfaceless platform
/// as the UI does, prints to stdout only, and stops at its bounds. The environment:
/// [`Setup::from_env`], and `AUDIT_ONLY` (a part of a scenario's name).
#[test]
#[ignore = "wall-clock: run by name on a quiet machine"]
fn timings() {
    let began = Instant::now();
    let setup = match Setup::from_env(Draws::Timed) {
        Ok(s) => s,
        Err(e) => failed("the environment", &e),
    };
    println!("{}", gpu_line());
    println!(
        "ms a frame, mean / worst, drawn offscreen on this machine's GPU: {}; drawn the {} way",
        setup.describe(),
        setup.candidate.name()
    );
    let all = match run(setup, &[]) {
        Ok(a) => a,
        Err(e) => failed("the timings", &e),
    };
    for (name, parts) in &all {
        println!("{}", timings_table(name, parts));
    }
    println!("{}", timings_table("All scenarios", &every_rows(&all)));
    footer(began);
}

fn compare_table(name: &str, parts: &[(String, Vec<Cost>)], size: (u32, u32)) -> String {
    use std::fmt::Write;
    let mut o = String::new();
    let _ = writeln!(o, "\n### {name}\n");
    let _ = writeln!(
        o,
        "| part | frames | frames that differ | pixels that differ (all, most in a frame) | of a million pixels drawn | largest channel difference (of 255) | where (x0,y0 to x1,y1) |"
    );
    let _ = writeln!(o, "|---|---|---|---|---|---|---|");
    for (label, f) in parts {
        if f.is_empty() {
            continue;
        }
        let diffs: Vec<pixels::Diff> = f.iter().filter_map(|c| c.diff).collect();
        let all = diffs
            .iter()
            .fold(pixels::Diff::default(), |a, d| a.with(*d));
        let whole = diffs.len() as f64 * f64::from(size.0) * f64::from(size.1);
        let _ = writeln!(
            o,
            "| {label} | {} | {} | {}, {} | {:.3} | {} | {} |",
            diffs.len(),
            diffs.iter().filter(|d| d.pixels > 0).count(),
            all.pixels,
            diffs.iter().map(|d| d.pixels).max().unwrap_or(0),
            if whole > 0.0 {
                1e6 * all.pixels as f64 / whole
            } else {
                0.0
            },
            all.most,
            all.area.map_or("-".to_string(), |r| format!(
                "{},{} to {},{}",
                r[0], r[1], r[2], r[3]
            )),
        );
    }
    o
}

/// The comparison, on the GPU of the machine it runs on: every frame of the scenarios drawn
/// twice, the shipped way and `AUDIT_CANDIDATE`'s (`crate::candidate`: names joined by `+`),
/// by two renderers on one context, both read back: the frames and pixels that differ, the
/// largest difference of a channel, and where. Run as [`timings`] is, by the name
/// `audit::compare`, with the same environment. It holds two frames and two sets of
/// textures at a time, never the frames of a run.
#[test]
#[ignore = "draws every frame twice: run by name"]
fn compare() {
    let began = Instant::now();
    let setup = match Setup::from_env(Draws::Compared) {
        Ok(s) => s,
        Err(e) => failed("the environment", &e),
    };
    if setup.candidate == Candidate::default() {
        failed(
            "the environment",
            &format!(
                "AUDIT_CANDIDATE names nothing to compare: {} (joined by +)",
                Candidate::NAMES.join(", ")
            ),
        );
    }
    println!("{}", gpu_line());
    println!(
        "the {} way against the shipped way, drawn offscreen on this machine's GPU: {}",
        setup.candidate.name(),
        setup.describe()
    );
    let all = match run(setup, &[]) {
        Ok(a) => a,
        Err(e) => failed("the comparison", &e),
    };
    for (name, parts) in &all {
        println!("{}", compare_table(name, parts, setup.size));
    }
    println!(
        "{}",
        compare_table("All scenarios", &every_rows(&all), setup.size)
    );
    footer(began);
}

/// What a scene holds, for the log: its sheets, each layer's shapes by kind (count, screens),
/// its captures.
fn dump(label: &str, r: &Rig) {
    let log = r.log.borrow();
    let Some(scene) = log.last.as_ref() else {
        return;
    };
    println!("\n#### {label}\n");
    let ground = ground::ground(scene, |t| log.model.pics.get(&t).is_some_and(|p| p.2));
    println!(
        "backdrop {:?}, frost {}, blur {}, sheets {:?}, ahead {:?}",
        scene.backdrop, scene.frost, scene.blur, ground.sheets, ground.ahead
    );
    for (i, l) in scene.layers.iter().enumerate() {
        let mut by: BTreeMap<&str, (u32, f64, f32, f32)> = BTreeMap::new();
        for s in &l.shapes {
            let plain = s.radius <= 0.0;
            let k = match shape_kind(s, plain).0 {
                "glass-rim" => "glass",
                k => k,
            };
            let e = by.entry(k).or_default();
            e.0 += 1;
            e.1 += cut(rect(s), &view()) / SCREEN;
            e.2 = e.2.max(s.w);
            e.3 = e.3.max(s.h);
        }
        let shapes: Vec<String> = by
            .iter()
            .map(|(k, (n, a, w, h))| format!("{k} x{n} {a:.3} (largest {w:.0}x{h:.0})"))
            .collect();
        let glyphs: f64 = l
            .glyphs
            .iter()
            .map(|g| cut(Rect::new(g.x, g.y, g.w, g.h), &view()) / SCREEN)
            .sum();
        println!(
            "- layer {i}: alpha {:.2}, fade {:?}, steady {}; {}; glyphs x{} {glyphs:.3}",
            l.alpha,
            l.fade,
            l.steady,
            shapes.join("; "),
            l.glyphs.len()
        );
    }
    let plan = levels::plan(scene);
    for (k, c) in plan.captures.iter().enumerate() {
        println!(
            "- capture {}: after {} of {} draws, region {:.0}x{:.0} at ({:.0},{:.0}) = {:.3} screens; wide {:.3}",
            k + 1,
            c.draws,
            plan.draws.len(),
            c.region.x1 - c.region.x0,
            c.region.y1 - c.region.y0,
            c.region.x0,
            c.region.y0,
            cut(c.region, &view()) / SCREEN,
            cut(c.wide, &view()) / SCREEN,
        );
    }
    // the largest shadows, and what of each lies under opaque glass drawn later
    let mut shadows: Vec<(f64, String)> = Vec::new();
    for l in &scene.layers {
        for s in &l.shapes {
            if s.kind == Kind::Shadow {
                shadows.push((
                    cut(rect(s), &view()) / SCREEN,
                    format!(
                        "{:.0}x{:.0} at ({:.0},{:.0}) blur {:.0} radius {:.0} opacity {:.2}",
                        s.w, s.h, s.x, s.y, s.a, s.radius, s.opacity
                    ),
                ));
            }
        }
    }
    shadows.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (a, what) in shadows.iter().take(6) {
        println!("- shadow {a:.3}: {what}");
    }
}

/// The scenes behind the numbers: `tools/tern/cargo.sh test -q -p tern-home-ui audit::scenes
/// -- --ignored --nocapture`.
/// One `Gl` to a context (`sys::gl::Bound`): a second load on the renderer's context fails
/// while the renderer has its own, and a renderer made after it is gone loads again.
#[test]
#[ignore = "needs GL on this machine: run by name"]
fn one_gl_to_a_context() {
    let fonts = Fonts::load().expect("the baked fonts");
    let (r, _) = Renderer::new(&fonts).expect("a renderer");
    let second = r.second_gl();
    assert!(
        second.as_ref().is_err_and(|e| e.contains("already")),
        "{second:?}"
    );
    // the renderer's twin draws through the same `Gl`, not a second one
    let twin = r.twin(&fonts).expect("a twin");
    drop(twin);
    assert!(r.second_gl().is_err());
    drop(r);
    let (r, _) = Renderer::new(&fonts).expect("a renderer after the first is gone");
    assert!(r.second_gl().is_err());
}

#[test]
#[ignore = "the audit's scene dumps: run by name"]
fn scenes() {
    let mut r = Rig::new(Setup::new(Draws::Counted, (1920, 1080))).expect("the rig");
    start(&mut r);
    r.next(Next::Plane(PlaneEvent::Redraw));
    r.rest();
    dump("Home at rest, the focus on the bar", &r);
    r.key(Key::Down);
    for _ in 0..5 {
        r.frame();
    }
    dump(
        "Home, the focus gliding from the bar to the hero (5 frames in)",
        &r,
    );
    r.rest();
    r.key(Key::Down);
    r.rest();
    r.key(Key::Right);
    for _ in 0..5 {
        r.frame();
    }
    dump("Home, along a row (5 frames in)", &r);
    r.rest();
    r.wait(400);
    r.rest();
    r.go(&[Key::Up, Key::Up]);
    r.key(Key::Right);
    for _ in 0..6 {
        r.frame();
    }
    dump("Tab change, Movies to TV (6 frames in)", &r);
    r.rest();
    r.wait(600);
    r.rest();
    r.go(&[Key::Left, Key::Down, Key::Right]);
    r.key(Key::Select);
    for _ in 0..30 {
        r.frame();
    }
    dump("Details opening (30 frames in)", &r);
    r.rest();
    dump("Details open, at rest", &r);
    r.go(&[Key::Back, Key::Up, Key::Right, Key::Right, Key::Right]);
    r.key(Key::Select);
    for _ in 0..6 {
        r.frame();
    }
    dump("Settings opening (6 frames in)", &r);
    r.rest();
    r.go(&[Key::Right]);
    r.key(Key::Down);
    for _ in 0..2 {
        r.frame();
    }
    dump("Settings, rows, the lens gliding (2 frames in)", &r);
    let mut w = Rig::new(Setup {
        set_up: false,
        ..Setup::new(Draws::Counted, (1920, 1080))
    })
    .expect("the rig");
    w.rest();
    w.next(Next::Plane(PlaneEvent::Redraw));
    w.rest();
    dump("The wizard's Welcome", &w);
}

/// What `crate::prepare` takes off the UI's thread, on this machine: the look through a
/// picture's pixels and a logo's shadow, the best of several runs each.
#[test]
#[ignore = "an audit: run it by name, in release, with --nocapture"]
fn prepare_times() {
    let lib = tern_api::library::fake::FakeLibrary::new();
    let solid = |w: u32, h: u32| Image {
        width: w,
        height: h,
        rgba: std::sync::Arc::new(vec![255u8; (w * h * 4) as usize]),
    };
    let logo = |w: u16, h: u16| lib.picture(tern_api::library::PictureId(53), w, h);
    let mut cases: Vec<(String, Image)> = vec![
        (
            "a backdrop, 1920x1080, opaque".to_string(),
            solid(1920, 1080),
        ),
        (
            "a backdrop, 3840x2160, opaque".to_string(),
            solid(3840, 2160),
        ),
        ("a poster, 484x726, opaque".to_string(), solid(484, 726)),
    ];
    for (w, h) in [(520, 150), (1040, 300)] {
        if let Ok(image) = logo(w, h) {
            cases.push((
                format!("the fake's logo, {}x{}", image.width, image.height),
                image,
            ));
        }
    }
    println!("| picture | opaque | shadow | ms (best of 20) |");
    println!("|---|---|---|---|");
    for (name, image) in cases {
        let mut best = f64::MAX;
        let mut last = None;
        for _ in 0..20 {
            let t0 = Instant::now();
            let p = crate::prepare::prepare(&image);
            best = best.min(t0.elapsed().as_secs_f64() * 1000.0);
            last = Some(p);
        }
        let Some(p) = last else { continue };
        let shadow = p
            .shadow
            .map_or("none".to_string(), |s| format!("{}x{}", s.width, s.height));
        println!("| {name} | {} | {shadow} | {best:.3} |", p.opaque);
    }
}
