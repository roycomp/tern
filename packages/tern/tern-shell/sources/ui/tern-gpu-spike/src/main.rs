// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! tern-gpu-spike: the first GPU spike for Tern's real UI (docs/decisions/0012-gpu-
//! prerequisites.md, point 6), phase 1: without the core and without video. A measuring
//! program, not a UI: run once at boot (tern-gpu-spike.service, in a TERN_UI=spike image)
//! before tern-shell, it takes the display, measures for well under two minutes, writes one
//! self-describing line per result (`gpu-spike: ...`) to stdout (the journal), gives the
//! display back and exits 0 whatever it found.
//!
//! In order: EGL on GBM over the KMS card and surfaceless on the render node (what they
//! report, the extensions ADR-0012 relies on); the display path the real UI will use (three
//! linear ARGB8888 1080p dumb buffers on the KMS card, each imported once into the GPU as an
//! EGLImage and drawn into through a framebuffer, shown on an overlay plane by an atomic
//! commit once its fence has signalled, in whatever mode the TV is in); frame times of a
//! fill, a UI-like scene, full-screen glass (RGBA16F and RGBA8, 1, 4 and 12 panels), glass
//! over a moving and over a still backdrop; the raster-store penalty; the cost of reading the
//! linear scanout buffer; memory and the shader compile. Then phase 2a's runs (`phase2a`):
//! the glass over the moving backdrop with its blur from a smaller copy, with its blur only
//! where the panels are, and the frame scaled into a 4K mode; last, one line ranking the
//! glass runs. A failure is a `FAILED` line and the program goes on with what it can still
//! do; every wait has a deadline, and a watchdog ends the program 15 s after its budget
//! whatever it is doing.
//!
//! The steps are this file, top to bottom; the parts they use: `kms` (the display), `frames`
//! (a run of frames), `render` and `shaders` (the GPU work), `scene` and `blur` (what is
//! drawn where, the blur chains, as data), `phase2a` (its runs), `report` (the lines),
//! `procinfo` (memory), `sys` (the bindings, the only `unsafe`).

#![deny(unsafe_code)]

mod args;
mod blur;
mod clock;
mod frames;
mod kms;
mod phase2a;
mod procinfo;
mod render;
mod report;
mod scene;
mod shaders;
#[allow(unsafe_code)]
mod sys;

use std::os::fd::AsFd;
use std::rc::Rc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use args::{Args, Parsed};
use clock::{Clock, Deadline, Monotonic, NS_PER_S};
use frames::{Limits, Pace, Rig, Slot};
use kms::Kms;
use render::{Glass, Renderer, Target};
use report::{Ranking, emit, failed, line, skipped};
use sys::drm::Card;
use sys::egl::{self, Context, Display, Egl, Image};
use sys::gbm::{self, Gbm};
use sys::gl::{self, Framebuffer, Gl, Query, Renderbuffer, TexFormat, Texture};

/// The watchdog ends the program this long after the budget.
const WATCHDOG_GRACE_S: u64 = 15;
/// How long to wait for the KMS card's node at boot.
const CARD_WAIT_MS: u64 = 5000;
/// The scanout buffers, as the core will lend them (ADR-0012, point 2).
const BUFFERS: usize = 3;
/// The pace with no display: 60 Hz.
const DEFAULT_PERIOD_NS: u64 = 16_666_667;
/// The frames of each readback run.
const READBACK_FRAMES: usize = 30;

/// The EGL extensions ADR-0012 relies on (of the display) and the platforms (of the client).
const EGL_WANTED: &[&str] = &[
    "EGL_KHR_surfaceless_context",
    "EGL_KHR_no_config_context",
    "EGL_KHR_fence_sync",
    "EGL_KHR_wait_sync",
    "EGL_ANDROID_native_fence_sync",
    "EGL_KHR_image_base",
    "EGL_EXT_image_dma_buf_import",
    "EGL_EXT_image_dma_buf_import_modifiers",
    "EGL_MESA_image_dma_buf_export",
];
const EGL_CLIENT_WANTED: &[&str] = &[
    "EGL_EXT_platform_base",
    "EGL_KHR_platform_gbm",
    "EGL_MESA_platform_surfaceless",
    "EGL_EXT_device_query",
];
/// The GLES extensions the glass and the video tap will use.
const GL_WANTED: &[&str] = &[
    "GL_OES_EGL_image",
    "GL_OES_EGL_image_external",
    "GL_OES_EGL_image_external_essl3",
    "GL_EXT_EGL_image_storage",
    "GL_EXT_color_buffer_half_float",
    "GL_EXT_color_buffer_float",
    "GL_EXT_shader_framebuffer_fetch",
    "GL_EXT_disjoint_timer_query",
];

fn main() {
    let clock = Monotonic;
    let t0 = clock.now_ns();
    let args = match args::parse(std::env::args().skip(1)) {
        Ok(Parsed::Run(a)) => a,
        Ok(Parsed::Help) => {
            print!("{}", args::USAGE);
            return;
        }
        Err(e) => {
            emit(&failed("arguments", &e));
            report::emit_err(args::USAGE);
            return;
        }
    };
    let watchdog = Watchdog::start(Duration::from_secs(
        u64::from(args.budget_s) + WATCHDOG_GRACE_S,
    ));
    emit(&line(&format!(
        "start: tern-gpu-spike {}, {} s per run, budget {} s, display {}",
        env!("CARGO_PKG_VERSION"),
        args.seconds,
        args.budget_s,
        if args.display { "taken" } else { "left alone" },
    )));
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| "unset".to_string());
    emit(&line(&format!(
        "environment: MESA_SHADER_CACHE_DISABLE={}, MESA_SHADER_CACHE_DIR={}, XDG_CACHE_HOME={}, HOME={}",
        env("MESA_SHADER_CACHE_DISABLE"),
        env("MESA_SHADER_CACHE_DIR"),
        env("XDG_CACHE_HOME"),
        env("HOME"),
    )));
    let budget = Deadline::at(t0 + u64::from(args.budget_s) * NS_PER_S);
    spike(&args, &clock, budget);
    emit(&line(&format!(
        "done in {:.1} s",
        clock::ms(clock.now_ns() - t0) / 1000.0
    )));
    watchdog.stop();
}

/// Ends the process (exit 0, a FAILED line first) if the main thread is still running at
/// its deadline: stuck in a driver call no deadline of the program's can reach.
struct Watchdog {
    stop: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Watchdog {
    fn start(after: Duration) -> Watchdog {
        let (tx, rx) = mpsc::channel::<()>();
        let spawned = thread::Builder::new()
            .name("watchdog".to_string())
            .spawn(move || match rx.recv_timeout(after) {
                Ok(()) | Err(RecvTimeoutError::Disconnected) => {}
                Err(RecvTimeoutError::Timeout) => {
                    report::emit_err(&failed(
                        "watchdog",
                        &format!("still running after {} s: ending now", after.as_secs()),
                    ));
                    sys::os::exit_now(0);
                }
            });
        let thread = match spawned {
            Ok(t) => Some(t),
            Err(e) => {
                emit(&failed("watchdog", &format!("no thread: {e}")));
                None
            }
        };
        Watchdog {
            stop: Some(tx),
            thread,
        }
    }

    fn stop(mut self) {
        self.end();
    }

    fn end(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.end();
    }
}

fn memory(stage: &str) {
    emit(&line(&procinfo::memory_text(stage, &procinfo::memory())));
}

/// `present: a, b; absent: c` for the names in `wanted`.
fn present_absent(wanted: &[&str], has: &dyn Fn(&str) -> bool) -> String {
    let (yes, no): (Vec<&str>, Vec<&str>) = wanted.iter().partition(|n| has(n));
    let list = |v: &[&str]| {
        if v.is_empty() {
            "none".to_string()
        } else {
            v.join(" ")
        }
    };
    format!("present: {}; absent: {}", list(&yes), list(&no))
}

/// A long list over as many lines as it takes, each `label (i/n): ...`.
fn emit_list(label: &str, items: &[String]) {
    const CHUNK: usize = 600;
    let mut chunks: Vec<String> = Vec::new();
    for item in items {
        match chunks.last_mut() {
            Some(c) if c.len() + 1 + item.len() <= CHUNK => {
                c.push(' ');
                c.push_str(item);
            }
            Some(_) | None => chunks.push(item.clone()),
        }
    }
    let n = chunks.len();
    for (i, c) in chunks.iter().enumerate() {
        emit(&line(&format!("{label} ({}/{n}): {c}", i + 1)));
    }
}

fn within_budget(name: &str, clock: &dyn Clock, budget: Deadline) -> bool {
    if budget.passed(clock) {
        emit(&skipped(name, "over the time budget"));
        return false;
    }
    true
}

/// What an EGL display reports.
fn report_display(label: &str, d: &Display, init_ms: f64) {
    emit(&line(&format!(
        "egl {label}: EGL {}.{} ({}), vendor {}, client apis {}, initialised in {init_ms:.1} ms",
        d.version.0,
        d.version.1,
        d.string(egl::EGL_VERSION),
        d.string(egl::EGL_VENDOR),
        d.string(egl::EGL_CLIENT_APIS),
    )));
    emit(&line(&format!(
        "egl {label} extensions ADR-0012 relies on: {}",
        present_absent(EGL_WANTED, &|n| d.has(n))
    )));
}

/// What a GL context reports.
fn report_gl(label: &str, gl: &Gl, full: bool) {
    emit(&line(&format!(
        "gl {label}: {}; renderer {}; vendor {}; {}; max texture {}",
        gl.string(gl::VERSION),
        gl.string(gl::RENDERER),
        gl.string(gl::VENDOR),
        gl.string(gl::SHADING_LANGUAGE_VERSION),
        gl.integer(gl::MAX_TEXTURE_SIZE),
    )));
    if !full {
        return;
    }
    emit(&line(&format!(
        "gl {label} extensions the glass needs: {}",
        present_absent(GL_WANTED, &|n| gl.has(n))
    )));
    emit(&line(&format!(
        "gl {label}: timer queries {}; EGLImage targets {}",
        if gl.has_timer() {
            "present (GL_EXT_disjoint_timer_query, 64-bit results)"
        } else {
            "absent: no gpu times, only fence times"
        },
        if gl.has_image_target() {
            "present"
        } else {
            "absent"
        },
    )));
    emit_list(&format!("gl {label} all extensions"), gl.extensions());
}

/// Step 1a: an EGL display on GBM over the KMS card (Mesa's render-only path: vc4 allocates,
/// v3d renders), brought up, reported and closed again.
fn bring_up_gbm(egl: &Rc<Egl>, kms: &Kms, clock: &dyn Clock) {
    let name = "egl gbm";
    let gbm = match Gbm::load() {
        Ok(g) => g,
        Err(e) => return emit(&failed(name, &e)),
    };
    let dev = match gbm::Device::create(&gbm, kms.card().fd()) {
        Ok(d) => d,
        Err(e) => return emit(&failed(name, &e)),
    };
    let t = clock.now_ns();
    let display = match Display::gbm(egl, &dev) {
        Ok(d) => d,
        Err(e) => return emit(&failed(name, &e)),
    };
    let label = format!("gbm on {} (backend {})", kms.path, dev.backend());
    report_display(&label, &display, clock::ms(clock.now_ns() - t));
    let ctx = match Context::create_current(&display) {
        Ok(c) => c,
        Err(e) => return emit(&failed(name, &e)),
    };
    match Gl::load(&ctx) {
        Ok(gl) => report_gl(&label, &gl, false),
        Err(e) => emit(&failed(name, &e)),
    }
}

/// The buffers frames are drawn into: the KMS card's dumb buffers (linear, shown on the
/// plane), or, with no card, GPU textures (not shown).
struct Scanout {
    fbos: Vec<Framebuffer>,
    fbs: Vec<Option<u32>>,
    images: Vec<Rc<Image>>,
    _rbs: Vec<Renderbuffer>,
    _textures: Vec<Target>,
    linear: bool,
}

impl Scanout {
    fn slots(&self) -> Vec<Slot<'_>> {
        self.fbos
            .iter()
            .zip(&self.fbs)
            .map(|(fbo, fb)| Slot { fbo, fb: *fb })
            .collect()
    }

    /// Three dumb buffers on the card, each imported once (EGLImage, renderbuffer,
    /// framebuffer) and made a KMS framebuffer.
    fn dumb(
        kms: &mut Kms,
        display: &Rc<Display>,
        gl: &Rc<Gl>,
        clock: &dyn Clock,
    ) -> Result<Scanout, String> {
        let size = (scene::WIDTH, scene::HEIGHT);
        let t = clock.now_ns();
        let mut s = Scanout {
            fbos: Vec::new(),
            fbs: Vec::new(),
            images: Vec::new(),
            _rbs: Vec::new(),
            _textures: Vec::new(),
            linear: true,
        };
        let mut pitch = 0;
        let mut bytes = 0;
        for i in 0..BUFFERS {
            let (dumb, fd) = kms.dumb(size)?;
            pitch = dumb.pitch;
            bytes = dumb.size;
            let image = Rc::new(
                display
                    .import_dmabuf(fd.as_fd(), size, kms::AR24, dumb.pitch, Some(0))
                    .map_err(|e| format!("buffer {i}: import: {e}"))?,
            );
            drop(fd);
            let rb = Renderbuffer::from_image(gl, &image)
                .map_err(|e| format!("buffer {i}: renderbuffer: {e}"))?;
            let fbo = Framebuffer::of_renderbuffer(gl, &rb, size)
                .map_err(|e| format!("buffer {i}: {e}"))?;
            let fb = kms.add_fb(size, dumb.handle, dumb.pitch)?;
            s.fbos.push(fbo);
            s.fbs.push(Some(fb));
            s.images.push(image);
            s._rbs.push(rb);
        }
        emit(&line(&format!(
            "buffers: {BUFFERS} dumb {}x{} AR24 linear on {}, pitch {pitch}, {bytes} bytes each; \
             each imported once into the GPU (EGLImage, renderbuffer, framebuffer) and made a \
             KMS framebuffer ({}), in {:.1} ms",
            size.0,
            size.1,
            kms.path,
            s.fbs
                .iter()
                .flatten()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", "),
            clock::ms(clock.now_ns() - t),
        )));
        Ok(s)
    }

    /// Three RGBA8 GPU textures: frames are timed but not shown.
    fn textures(gl: &Rc<Gl>) -> Result<Scanout, String> {
        let mut s = Scanout {
            fbos: Vec::new(),
            fbs: Vec::new(),
            images: Vec::new(),
            _rbs: Vec::new(),
            _textures: Vec::new(),
            linear: false,
        };
        for _ in 0..BUFFERS {
            let t = Target::new(gl, (scene::WIDTH, scene::HEIGHT), TexFormat::Rgba8)?;
            let fbo = Framebuffer::of_texture(gl, &t.tex)?;
            s.fbos.push(fbo);
            s.fbs.push(None);
            s._textures.push(t);
        }
        emit(&line(&format!(
            "buffers: {BUFFERS} rgba8 gpu textures {}x{} in place of scanout buffers (not shown, \
             not linear)",
            scene::WIDTH,
            scene::HEIGHT
        )));
        Ok(s)
    }
}

/// The commit test: the first buffer on the plane, scaled to the mode (a 4K mode: by the
/// plane, 2x); refused, then unscaled at the top left. Whether frames can be shown.
fn commit_test(kms: &mut Kms, fb: u32) -> bool {
    let size = (scene::WIDTH, scene::HEIGHT);
    let Some(out) = kms.output.as_ref() else {
        return false;
    };
    let (plane, dst, mode) = (out.plane_id, out.dst, out.mode);
    let what = |d: kms::Rect| {
        format!(
            "{}x{} AR24 linear on plane {plane} -> {}x{} at {},{} on {}{}",
            size.0,
            size.1,
            d.w,
            d.h,
            d.x,
            d.y,
            kms::mode_text(&mode),
            if (d.w, d.h) == size {
                " (1:1)"
            } else {
                " (scaled by the plane)"
            },
        )
    };
    match kms.test(fb, size) {
        Ok(()) => {
            emit(&line(&format!("commit test: {}: accepted", what(dst))));
            true
        }
        Err(e) => {
            emit(&line(&format!("commit test: {}: refused: {e}", what(dst))));
            let fits = u32::from(mode.hdisplay) >= size.0 && u32::from(mode.vdisplay) >= size.1;
            if (dst.w, dst.h) == size || !fits {
                return false;
            }
            let one = kms::Rect {
                x: 0,
                y: 0,
                w: size.0,
                h: size.1,
            };
            kms.set_dst(one);
            match kms.test(fb, size) {
                Ok(()) => {
                    emit(&line(&format!("commit test: {}: accepted", what(one))));
                    true
                }
                Err(e) => {
                    emit(&line(&format!("commit test: {}: refused: {e}", what(one))));
                    false
                }
            }
        }
    }
}

/// Whether a linear buffer the GPU allocates on its render node can be shown by the KMS
/// card (the alternative to the core lending dumb buffers: vc4 imports only buffers
/// contiguous in its DMA space).
fn render_node_buffer(kms: &Kms, can_test: bool) -> Result<String, String> {
    let mut found = None;
    for n in 128..136 {
        let path = format!("/dev/dri/renderD{n}");
        if let Ok(c) = Card::open(&path)
            && c.driver().is_ok_and(|d| d == "v3d")
        {
            found = Some((c, path));
            break;
        }
    }
    let (node, path) = found.ok_or("no v3d render node")?;
    let gbm = Gbm::load()?;
    let dev = gbm::Device::create(&gbm, node.fd())?;
    let size = (scene::WIDTH, scene::HEIGHT);
    let bo = gbm::Bo::linear(&dev, size, kms::AR24)?;
    let (stride, modifier) = (bo.stride(), bo.modifier());
    let what = format!(
        "a linear {}x{} buffer of {path} (gbm, pitch {stride}, modifier {modifier:#x})",
        size.0, size.1
    );
    let fd = bo.export()?;
    let card = kms.card();
    let handle = card
        .import(fd.as_fd())
        .map_err(|e| format!("{what}: {} refused the import: {e}", kms.path))?;
    let fb = card.add_fb2(size, kms::AR24, handle, stride);
    let result = match fb {
        Err(e) => format!("{what}: imported, but addfb refused: {e}"),
        Ok(fb) => {
            let test = if can_test {
                match kms.test(fb, size) {
                    Ok(()) => "commit test accepted".to_string(),
                    Err(e) => format!("commit test refused: {e}"),
                }
            } else {
                "no commit test (no display)".to_string()
            };
            let _ = card.rm_fb(fb);
            format!("{what}: import ok, addfb ok, {test}")
        }
    };
    let _ = card.gem_close(handle);
    Ok(result)
}

/// One run, its line, and the fall back to clock pacing if the display failed in it; its
/// average GPU time.
fn run_one(
    rig: &mut Rig<'_>,
    pace: &mut Pace,
    name: &str,
    slots: &[Slot<'_>],
    limits: Limits,
    draw: &mut dyn FnMut(&Framebuffer, f64),
) -> Option<f64> {
    run_noted(rig, pace, name, slots, limits, None, draw)
}

/// The same, the line also giving the flips' interval against `flip_period_ms` if asked.
fn run_noted(
    rig: &mut Rig<'_>,
    pace: &mut Pace,
    name: &str,
    slots: &[Slot<'_>],
    limits: Limits,
    flip_period_ms: Option<f64>,
    draw: &mut dyn FnMut(&Framebuffer, f64),
) -> Option<f64> {
    let mut result = frames::run(rig, name, *pace, slots, &limits, draw);
    if let Some(p) = flip_period_ms {
        result.note_flip_interval(p);
    }
    emit(&result.line());
    let lost = result
        .stopped
        .as_deref()
        .is_some_and(|s| s.starts_with("display:"));
    if lost && matches!(pace, Pace::Flips) {
        emit(&failed(
            "display",
            "lost during a run: the next runs are clock-paced, not shown",
        ));
        *pace = Pace::Clock {
            period_ns: DEFAULT_PERIOD_NS,
        };
    }
    result.gpu.avg()
}

/// The program's steps, in order.
fn spike(args: &Args, clock: &dyn Clock, budget: Deadline) {
    memory("start");

    // The KMS card first: master before anything else opens it.
    let mut kms = match Kms::open(clock, Deadline::after_ms(clock, CARD_WAIT_MS)) {
        Ok(k) => {
            emit(&line(&format!(
                "kms: {} (vc4), universal planes, atomic",
                k.path
            )));
            Some(k)
        }
        Err(e) => {
            emit(&failed("kms", &e));
            None
        }
    };

    // 1. EGL and GLES.
    let egl = match Egl::load() {
        Ok(e) => e,
        Err(e) => {
            emit(&failed("egl", &e));
            memory("end");
            return;
        }
    };
    let client = egl.client_extensions();
    emit(&line(&format!(
        "egl client extensions: {}",
        present_absent(EGL_CLIENT_WANTED, &|n| egl::has_token(&client, n))
    )));
    match kms.as_ref() {
        Some(k) => bring_up_gbm(&egl, k, clock),
        None => emit(&skipped("egl gbm", "no KMS card")),
    }
    let t = clock.now_ns();
    let display = match Display::surfaceless(&egl) {
        Ok(d) => d,
        Err(e) => {
            emit(&failed("egl surfaceless", &e));
            memory("end");
            return;
        }
    };
    report_display("surfaceless", &display, clock::ms(clock.now_ns() - t));
    emit_list(
        "egl surfaceless all extensions",
        &display
            .string(egl::EGL_EXTENSIONS)
            .split_ascii_whitespace()
            .map(str::to_string)
            .collect::<Vec<_>>(),
    );
    let ctx = match Context::create_current(&display) {
        Ok(c) => c,
        Err(e) => {
            emit(&failed("egl surfaceless context", &e));
            memory("end");
            return;
        }
    };
    let gl = match Gl::load(&ctx) {
        Ok(g) => g,
        Err(e) => {
            emit(&failed("gl", &e));
            memory("end");
            return;
        }
    };
    report_gl("surfaceless", &gl, true);
    memory("after egl");

    // 2. The display path.
    let mut have_output = false;
    if let Some(k) = kms.as_mut() {
        if !args.display {
            emit(&skipped("display", "--no-display"));
        } else {
            match k.setup_output() {
                Ok(()) => {
                    have_output = true;
                    if let Some(out) = k.output.as_ref() {
                        emit(&line(&format!("display: {}", out.describe())));
                    }
                }
                Err(e) => emit(&failed("display", &e)),
            }
        }
    }
    let scan = match kms.as_mut().map(|k| Scanout::dumb(k, &display, &gl, clock)) {
        Some(Ok(s)) => Some(s),
        Some(Err(e)) => {
            emit(&failed("buffers", &e));
            None
        }
        None => None,
    };
    let scan = match scan {
        Some(s) => s,
        None => match Scanout::textures(&gl) {
            Ok(s) => s,
            Err(e) => {
                emit(&failed("buffers", &e));
                memory("end");
                return;
            }
        },
    };
    let mut flips = false;
    if let (Some(k), true, Some(Some(fb))) = (kms.as_mut(), have_output, scan.fbs.first()) {
        flips = commit_test(k, *fb);
    }
    match kms.as_ref() {
        Some(k) => match render_node_buffer(k, flips) {
            Ok(text) => emit(&line(&format!("render-node buffer into kms: {text}"))),
            Err(e) => emit(&failed("render-node buffer into kms", &e)),
        },
        None => emit(&skipped("render-node buffer into kms", "no KMS card")),
    }

    // The programs: compiled cold (the unit points Mesa's cache at an empty tmpfs).
    let (programs, times) = match render::compile_all(&gl) {
        Ok(p) => p,
        Err(e) => {
            emit(&failed("shaders", &e));
            memory("end");
            return;
        }
    };
    emit(&line(&format!(
        "shaders, first compile: {}",
        compile_text(&times)
    )));
    let mut r = match Renderer::new(&gl, programs) {
        Ok(r) => r,
        Err(e) => {
            emit(&failed("renderer", &e));
            memory("end");
            return;
        }
    };
    memory("after setup");

    // 3-4. The runs, most important first; each skipped once the budget is gone.
    let queries: Vec<Query> = (0..frames::QUERIES)
        .filter_map(|_| Query::new(&gl))
        .collect();
    let mut pace = if flips {
        Pace::Flips
    } else {
        let period_ns = kms
            .as_ref()
            .and_then(|k| k.output.as_ref())
            .map_or(DEFAULT_PERIOD_NS, |o| o.period_ns);
        Pace::Clock { period_ns }
    };
    let slots = scan.slots();
    let secs = f64::from(args.seconds);
    let limits = |seconds: f64, max_frames: usize| Limits {
        seconds,
        max_frames,
        deadline: budget,
    };
    let mut rig = Rig {
        clock,
        display: &display,
        gl: &gl,
        queries: &queries,
        kms: kms.as_mut(),
    };
    // every glass run's gpu time, for the line ranking them at the end
    let mut ranking = Ranking::default();
    if args.steps.fill && within_budget("fill", clock, budget) {
        run_one(
            &mut rig,
            &mut pace,
            "fill 1080p (a clear)",
            &slots,
            limits(secs, usize::MAX),
            &mut |dst, t| r.fill(dst, t),
        );
    }
    if args.steps.ui && within_budget("ui", clock, budget) {
        run_one(
            &mut rig,
            &mut pace,
            "ui scene 1080p (gradient, 25 rounded textured cards, 30 text quads)",
            &slots,
            limits(secs, usize::MAX),
            &mut |dst, t| r.ui(dst, t),
        );
    }
    for (step, format) in [
        (args.steps.glass || args.steps.video, TexFormat::Rgba16f),
        (args.steps.glass8, TexFormat::Rgba8),
    ] {
        if !step || !within_budget(&format!("glass {}", format.name()), clock, budget) {
            continue;
        }
        let g = match Glass::new(&gl, format) {
            Ok(g) => g,
            Err(e) => {
                emit(&failed(&format!("glass {}", format.name()), &e));
                continue;
            }
        };
        let f = format.name();
        let mib = g.bytes() as f64 / (1024.0 * 1024.0);
        let glass_runs = args.steps.glass || format == TexFormat::Rgba8;
        for n in [1, 4, 12] {
            if !glass_runs || !within_budget(&format!("glass {f} {n}"), clock, budget) {
                continue;
            }
            let gpu = run_one(
                &mut rig,
                &mut pace,
                &format!(
                    "glass 1080p {f}, {n} panel{} (ui scene as backdrop, blur 1/2-1/8 and back, \
                     composite with refraction and specular; targets {mib:.1} MiB)",
                    if n == 1 { "" } else { "s" },
                ),
                &slots,
                limits(secs, usize::MAX),
                &mut |dst, t| {
                    r.ui(g.backdrop(), t);
                    r.blur(&g);
                    r.composite(&g, dst, n, t);
                },
            );
            ranking.add(&format!("{} {n}p ui", phase2a::short_format(format)), gpu);
        }
        memory(&format!("after glass {f}"));
        if format != TexFormat::Rgba16f || !args.steps.video {
            continue;
        }
        if within_budget("glass over a moving backdrop", clock, budget) {
            let gpu = run_one(
                &mut rig,
                &mut pace,
                &format!(
                    "glass 1080p {f}, 4 panels over a moving backdrop (a pattern standing in \
                     for video, redrawn and blurred every frame)"
                ),
                &slots,
                limits(secs, usize::MAX),
                &mut |dst, t| {
                    r.pattern(g.backdrop(), t);
                    r.blur(&g);
                    r.composite(&g, dst, 4, t);
                },
            );
            ranking.add("16f 4p moving", gpu);
        }
        if within_budget("glass over a still backdrop", clock, budget) {
            r.pattern(g.backdrop(), 0.0);
            r.blur(&g);
            let gpu = run_one(
                &mut rig,
                &mut pace,
                &format!(
                    "glass 1080p {f}, 4 panels over a still backdrop (blurred once, only the \
                     composite each frame)"
                ),
                &slots,
                limits(secs, usize::MAX),
                &mut |dst, t| r.composite(&g, dst, 4, t),
            );
            ranking.add("16f 4p still", gpu);
        }
    }

    // The raster-store penalty and the readback rule need the linear buffers and GPU
    // textures of their own.
    let wants_textures = args.steps.raster || args.steps.readback;
    let gpu_targets: Vec<Target> = if wants_textures && scan.linear {
        (0..BUFFERS)
            .filter_map(|_| {
                Target::new(&gl, (scene::WIDTH, scene::HEIGHT), TexFormat::Rgba8)
                    .map_err(|e| emit(&failed("gpu textures", &e)))
                    .ok()
            })
            .collect()
    } else {
        Vec::new()
    };
    let have_targets = gpu_targets.len() == BUFFERS;
    if args.steps.raster {
        if !scan.linear || !have_targets {
            emit(&skipped(
                "raster",
                "no linear scanout buffers or gpu textures",
            ));
        } else if within_budget("raster", clock, budget) {
            let half = (secs / 2.0).max(1.0);
            let gpu_slots: Vec<Slot<'_>> = gpu_targets
                .iter()
                .map(|t| Slot {
                    fbo: &t.fbo,
                    fb: None,
                })
                .collect();
            let mut free = Pace::Free;
            run_one(
                &mut rig,
                &mut free,
                "raster: ui scene into the linear scanout buffer",
                &slots,
                limits(half, usize::MAX),
                &mut |dst, t| r.ui(dst, t),
            );
            run_one(
                &mut rig,
                &mut free,
                "raster: ui scene into a gpu texture (v3d's own tiled layout)",
                &gpu_slots,
                limits(half, usize::MAX),
                &mut |dst, t| r.ui(dst, t),
            );
            let staging = &gpu_targets[0];
            run_one(
                &mut rig,
                &mut free,
                "raster: ui scene into a gpu texture, then copied into the linear scanout buffer",
                &slots,
                limits(half, usize::MAX),
                &mut |dst, t| {
                    r.ui(&staging.fbo, t);
                    r.copy(&staging.tex, dst);
                },
            );
        }
    }
    if args.steps.readback {
        let source = scan
            .images
            .first()
            .map(|image| Texture::from_image(&gl, image, (scene::WIDTH, scene::HEIGHT)));
        match (source, have_targets) {
            (Some(Ok(linear)), true) if within_budget("readback", clock, budget) => {
                // copies into the second and third texture; the first is the comparison's
                // source
                let into: Vec<Slot<'_>> = gpu_targets[1..]
                    .iter()
                    .map(|t| Slot {
                        fbo: &t.fbo,
                        fb: None,
                    })
                    .collect();
                let mut free = Pace::Free;
                run_one(
                    &mut rig,
                    &mut free,
                    "readback: sampling the linear scanout buffer (a full-screen copy of it into \
                     a gpu texture; what UI authors must never do)",
                    &into,
                    limits(secs, READBACK_FRAMES),
                    &mut |dst, _| r.copy(&linear, dst),
                );
                let source = &gpu_targets[0];
                run_one(
                    &mut rig,
                    &mut free,
                    "readback: the same copy from a gpu texture, for comparison",
                    &into,
                    limits(secs, READBACK_FRAMES),
                    &mut |dst, _| r.copy(&source.tex, dst),
                );
            }
            (Some(Ok(_)), true) => {}
            (Some(Err(e)), _) => emit(&failed("readback", &e)),
            (None, _) | (Some(Ok(_)), false) => {
                emit(&skipped(
                    "readback",
                    "no linear scanout buffers or gpu textures",
                ));
            }
        }
    }
    // Phase 2a: the cheaper blurs and the 4K mode, after phase 1's runs so those run as
    // they did.
    if args.steps.smaller || args.steps.region || args.steps.four_k {
        phase2a::Runs {
            rig: &mut rig,
            pace: &mut pace,
            slots: &slots,
            renderer: &mut r,
            gl: &gl,
            seconds: secs,
            budget,
            ranking: &mut ranking,
        }
        .run(args.steps.smaller, args.steps.region, args.steps.four_k);
    }
    // (the runs' hold on the card ends here)
    memory("end of runs");

    // 5. The compile again: Mesa's shader cache, if it is on, has every program now.
    match render::compile_all(&gl) {
        Ok((_, times)) => emit(&line(&format!(
            "shaders, second compile (Mesa's shader cache warm if on): {}",
            compile_text(&times)
        ))),
        Err(e) => emit(&failed("shaders, second compile", &e)),
    }

    // The display back: the plane off; dropping the card removes the framebuffers and dumb
    // buffers, and closing it gives the console back.
    if let Some(k) = kms.as_mut() {
        k.settle(clock);
        k.plane_off(clock);
        emit(&line(
            "display: plane off, framebuffers removed, card closed",
        ));
    }
    emit(&ranking.line());
    // the rest is dropped in reverse order of creation: GL objects, the context, the
    // display, EGL, and last the card (with its framebuffers and dumb buffers)
}

/// `8 programs in 312.4 ms; slowest glass 120.1 ms; each: card 20.1, ...`.
fn compile_text(times: &[(&str, f64)]) -> String {
    let total = times.iter().fold(0.0, |sum, t| sum + t.1);
    let slowest = times.iter().max_by(|a, b| a.1.total_cmp(&b.1));
    let each: Vec<String> = times.iter().map(|(n, ms)| format!("{n} {ms:.1}")).collect();
    format!(
        "{} programs in {total:.1} ms; slowest {}; each (ms): {}",
        times.len(),
        slowest.map_or("n/a".to_string(), |(n, ms)| format!("{n} {ms:.1} ms")),
        each.join(", "),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_are_listed_present_and_absent() {
        let have = ["EGL_KHR_fence_sync", "EGL_KHR_image_base"];
        assert_eq!(
            present_absent(
                &[
                    "EGL_KHR_fence_sync",
                    "EGL_KHR_wait_sync",
                    "EGL_KHR_image_base"
                ],
                &|n| have.contains(&n)
            ),
            "present: EGL_KHR_fence_sync EGL_KHR_image_base; absent: EGL_KHR_wait_sync"
        );
        assert_eq!(
            present_absent(&["A"], &|_| false),
            "present: none; absent: A"
        );
    }

    #[test]
    fn compile_times_read_in_one_line() {
        assert_eq!(
            compile_text(&[("card", 20.04), ("glass", 120.06)]),
            "2 programs in 140.1 ms; slowest glass 120.1 ms; each (ms): card 20.0, glass 120.1"
        );
        assert_eq!(
            compile_text(&[]),
            "0 programs in 0.0 ms; slowest n/a; each (ms): "
        );
    }
}
