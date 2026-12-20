// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Binding module: GLES 3.0 (Mesa's libGLESv2, opened at run time), with GL_OES_EGL_image
//! (a texture or renderbuffer from an EGLImage) and GL_EXT_disjoint_timer_query (GPU time).
//! Constants and prototypes: `GLES3/gl3.h` and `GLES2/gl2ext.h` as Mesa 26.3.1 installs them.
//!
//! Why the safe functions here are sound: a GL call is defined when a context is current on
//! the calling thread and its pointer arguments are valid for what GL reads or writes. A
//! [`Gl`] exists only while its [`Context`] does, which is current on the thread that made it
//! from creation to drop (one at a time), and `Gl` is neither `Send` nor `Sync`, nor is
//! anything holding it; so every call here runs on that thread with that context current.
//! Shared with the probe front end (`ui/probe`), which includes this file by path: what only
//! the probe uses is marked so. GL errors
//! (a bad name, a wrong state) are recorded by GL, not undefined behaviour. Draws read vertex
//! data only from a [`Mesh`]'s own buffer within what was uploaded, or no attribute at all
//! ([`Gl::draw_fullscreen`]). Each block says which pointers it passes.

use std::cell::Cell;
use std::ffi::{CString, c_char, c_void};
use std::rc::Rc;

use super::egl::{Context, Image, static_str};

type GLenum = u32;
type GLuint = u32;
type GLint = i32;
type GLsizei = i32;
type GLfloat = f32;
type GLboolean = u8;
type GLbitfield = u32;
type GLsizeiptr = isize;
type GLeglImageOES = *mut c_void;

pub const VENDOR: GLenum = 0x1F00;
pub const RENDERER: GLenum = 0x1F01;
pub const VERSION: GLenum = 0x1F02;
pub const SHADING_LANGUAGE_VERSION: GLenum = 0x8B8C;
pub const MAX_TEXTURE_SIZE: GLenum = 0x0D33;
const EXTENSIONS: GLenum = 0x1F03;
const NUM_EXTENSIONS: GLenum = 0x821D;
const NO_ERROR: GLenum = 0;
const TRIANGLES: GLenum = 0x0004;
const FLOAT: GLenum = 0x1406;
const UNSIGNED_BYTE: GLenum = 0x1401;
const ARRAY_BUFFER: GLenum = 0x8892;
const STREAM_DRAW: GLenum = 0x88E0;
const VERTEX_SHADER: GLenum = 0x8B31;
const FRAGMENT_SHADER: GLenum = 0x8B30;
const COMPILE_STATUS: GLenum = 0x8B81;
const LINK_STATUS: GLenum = 0x8B82;
const INFO_LOG_LENGTH: GLenum = 0x8B84;
const TEXTURE_2D: GLenum = 0x0DE1;
const TEXTURE_EXTERNAL_OES: GLenum = 0x8D65;
const TEXTURE0: GLenum = 0x84C0;
const TEXTURE_MIN_FILTER: GLenum = 0x2801;
const TEXTURE_MAG_FILTER: GLenum = 0x2800;
const TEXTURE_WRAP_S: GLenum = 0x2802;
const TEXTURE_WRAP_T: GLenum = 0x2803;
const LINEAR: GLint = 0x2601;
const LINEAR_MIPMAP_LINEAR: GLint = 0x2703;
const CLAMP_TO_EDGE: GLint = 0x812F;
const RGBA: GLenum = 0x1908;
const RGBA8: GLenum = 0x8058;
const RGBA16F: GLenum = 0x881A;
const UNPACK_ALIGNMENT: GLenum = 0x0CF5;
const FRAMEBUFFER: GLenum = 0x8D40;
const RENDERBUFFER: GLenum = 0x8D41;
const COLOR_ATTACHMENT0: GLenum = 0x8CE0;
const FRAMEBUFFER_COMPLETE: GLenum = 0x8CD5;
const COLOR_BUFFER_BIT: GLbitfield = 0x0000_4000;
const BLEND: GLenum = 0x0BE2;
const SCISSOR_TEST: GLenum = 0x0C11;
const ONE: GLenum = 1;
const ONE_MINUS_SRC_ALPHA: GLenum = 0x0303;
const CONSTANT_ALPHA: GLenum = 0x8003;
const QUERY_RESULT: GLenum = 0x8866;
const QUERY_RESULT_AVAILABLE: GLenum = 0x8867;
const TIME_ELAPSED_EXT: GLenum = 0x88BF;
const GPU_DISJOINT_EXT: GLenum = 0x8FBB;

functions! {
    /// GLES 3.0's core (GLES3/gl3.h), libGLESv2's exports.
    struct Core {
        glGetError = c"glGetError": fn() -> GLenum;
        glGetString = c"glGetString": fn(GLenum) -> *const c_char;
        glGetStringi = c"glGetStringi": fn(GLenum, GLuint) -> *const c_char;
        glGetIntegerv = c"glGetIntegerv": fn(GLenum, *mut GLint);
        glEnable = c"glEnable": fn(GLenum);
        glDisable = c"glDisable": fn(GLenum);
        glBlendFunc = c"glBlendFunc": fn(GLenum, GLenum);
        glBlendFuncSeparate = c"glBlendFuncSeparate": fn(GLenum, GLenum, GLenum, GLenum);
        glBlendColor = c"glBlendColor": fn(GLfloat, GLfloat, GLfloat, GLfloat);
        glViewport = c"glViewport": fn(GLint, GLint, GLsizei, GLsizei);
        glScissor = c"glScissor": fn(GLint, GLint, GLsizei, GLsizei);
        glClearColor = c"glClearColor": fn(GLfloat, GLfloat, GLfloat, GLfloat);
        glClear = c"glClear": fn(GLbitfield);
        glFlush = c"glFlush": fn();
        glCreateShader = c"glCreateShader": fn(GLenum) -> GLuint;
        glShaderSource = c"glShaderSource":
            fn(GLuint, GLsizei, *const *const c_char, *const GLint);
        glCompileShader = c"glCompileShader": fn(GLuint);
        glGetShaderiv = c"glGetShaderiv": fn(GLuint, GLenum, *mut GLint);
        glGetShaderInfoLog = c"glGetShaderInfoLog": fn(GLuint, GLsizei, *mut GLsizei, *mut c_char);
        glDeleteShader = c"glDeleteShader": fn(GLuint);
        glCreateProgram = c"glCreateProgram": fn() -> GLuint;
        glAttachShader = c"glAttachShader": fn(GLuint, GLuint);
        glLinkProgram = c"glLinkProgram": fn(GLuint);
        glGetProgramiv = c"glGetProgramiv": fn(GLuint, GLenum, *mut GLint);
        glGetProgramInfoLog = c"glGetProgramInfoLog":
            fn(GLuint, GLsizei, *mut GLsizei, *mut c_char);
        glDeleteProgram = c"glDeleteProgram": fn(GLuint);
        glUseProgram = c"glUseProgram": fn(GLuint);
        glGetUniformLocation = c"glGetUniformLocation": fn(GLuint, *const c_char) -> GLint;
        glUniform1i = c"glUniform1i": fn(GLint, GLint);
        glUniform1f = c"glUniform1f": fn(GLint, GLfloat);
        glUniform2f = c"glUniform2f": fn(GLint, GLfloat, GLfloat);
        glGenBuffers = c"glGenBuffers": fn(GLsizei, *mut GLuint);
        glDeleteBuffers = c"glDeleteBuffers": fn(GLsizei, *const GLuint);
        glBindBuffer = c"glBindBuffer": fn(GLenum, GLuint);
        glBufferData = c"glBufferData": fn(GLenum, GLsizeiptr, *const c_void, GLenum);
        glGenVertexArrays = c"glGenVertexArrays": fn(GLsizei, *mut GLuint);
        glDeleteVertexArrays = c"glDeleteVertexArrays": fn(GLsizei, *const GLuint);
        glBindVertexArray = c"glBindVertexArray": fn(GLuint);
        glEnableVertexAttribArray = c"glEnableVertexAttribArray": fn(GLuint);
        glVertexAttribPointer = c"glVertexAttribPointer":
            fn(GLuint, GLint, GLenum, GLboolean, GLsizei, *const c_void);
        glDrawArrays = c"glDrawArrays": fn(GLenum, GLint, GLsizei);
        glGenTextures = c"glGenTextures": fn(GLsizei, *mut GLuint);
        glDeleteTextures = c"glDeleteTextures": fn(GLsizei, *const GLuint);
        glBindTexture = c"glBindTexture": fn(GLenum, GLuint);
        glActiveTexture = c"glActiveTexture": fn(GLenum);
        glTexParameteri = c"glTexParameteri": fn(GLenum, GLenum, GLint);
        glTexStorage2D = c"glTexStorage2D": fn(GLenum, GLsizei, GLenum, GLsizei, GLsizei);
        glGenerateMipmap = c"glGenerateMipmap": fn(GLenum);
        glGenSamplers = c"glGenSamplers": fn(GLsizei, *mut GLuint);
        glDeleteSamplers = c"glDeleteSamplers": fn(GLsizei, *const GLuint);
        glBindSampler = c"glBindSampler": fn(GLuint, GLuint);
        glSamplerParameteri = c"glSamplerParameteri": fn(GLuint, GLenum, GLint);
        glTexSubImage2D = c"glTexSubImage2D":
            fn(GLenum, GLint, GLint, GLint, GLsizei, GLsizei, GLenum, GLenum, *const c_void);
        glPixelStorei = c"glPixelStorei": fn(GLenum, GLint);
        glGenFramebuffers = c"glGenFramebuffers": fn(GLsizei, *mut GLuint);
        glDeleteFramebuffers = c"glDeleteFramebuffers": fn(GLsizei, *const GLuint);
        glBindFramebuffer = c"glBindFramebuffer": fn(GLenum, GLuint);
        glFramebufferTexture2D = c"glFramebufferTexture2D":
            fn(GLenum, GLenum, GLenum, GLuint, GLint);
        glFramebufferRenderbuffer = c"glFramebufferRenderbuffer":
            fn(GLenum, GLenum, GLenum, GLuint);
        glCheckFramebufferStatus = c"glCheckFramebufferStatus": fn(GLenum) -> GLenum;
        glInvalidateFramebuffer = c"glInvalidateFramebuffer":
            fn(GLenum, GLsizei, *const GLenum);
        glGenRenderbuffers = c"glGenRenderbuffers": fn(GLsizei, *mut GLuint);
        glDeleteRenderbuffers = c"glDeleteRenderbuffers": fn(GLsizei, *const GLuint);
        glBindRenderbuffer = c"glBindRenderbuffer": fn(GLenum, GLuint);
        glGenQueries = c"glGenQueries": fn(GLsizei, *mut GLuint);
        glDeleteQueries = c"glDeleteQueries": fn(GLsizei, *const GLuint);
        glBeginQuery = c"glBeginQuery": fn(GLenum, GLuint);
        glEndQuery = c"glEndQuery": fn(GLenum);
        glGetQueryObjectuiv = c"glGetQueryObjectuiv": fn(GLuint, GLenum, *mut GLuint);
    }
}

functions! {
    /// GL_OES_EGL_image (GLES2/gl2ext.h), by eglGetProcAddress.
    struct ImageTarget {
        glEGLImageTargetTexture2DOES = c"glEGLImageTargetTexture2DOES": fn(GLenum, GLeglImageOES);
        glEGLImageTargetRenderbufferStorageOES = c"glEGLImageTargetRenderbufferStorageOES":
            fn(GLenum, GLeglImageOES);
    }
}

functions! {
    /// GL_EXT_disjoint_timer_query's 64-bit result (GLES2/gl2ext.h), by eglGetProcAddress.
    /// The queries themselves are GLES 3's (glBeginQuery with GL_TIME_ELAPSED_EXT).
    struct Timer {
        glGetQueryObjectui64vEXT = c"glGetQueryObjectui64vEXT": fn(GLuint, GLenum, *mut u64);
    }
}

/// What the wrapper last bound in its context (0: nothing, as a new context has it): a bind
/// of what is bound already is not sent again. It holds because every bind of these goes
/// through the wrapper: there is one `Gl` to a context ([`Gl::load`] fails on a context that
/// has one, `Context::claim_gl`), a context is current on one thread from its making to its
/// drop (`egl::Context`), and nothing else calls into it; and because a name that is deleted
/// is forgotten here as GL forgets it, so that the same number given out again is bound
/// again. The SAFETY comments below that say "bound" (a mesh's array, a texture or a
/// framebuffer just made) rest on this.
#[derive(Default)]
struct Bound {
    program: Cell<GLuint>,
    /// Texture unit 0 (the only unit used), the 2D target.
    texture_2d: Cell<GLuint>,
    /// Texture unit 0, the external target.
    texture_external: Cell<GLuint>,
    vertex_array: Cell<GLuint>,
}

/// GLES on the current context. Holds the context, so the context outlives every GL object
/// (each holds its `Gl`). One `Gl` to a context, enforced by [`Gl::load`]: it remembers what
/// it bound ([`Bound`]).
pub struct Gl {
    f: Core,
    image: Option<ImageTarget>,
    timer: Option<Timer>,
    extensions: Vec<String>,
    empty_vao: GLuint,
    bound: Bound,
    _ctx: Rc<Context>,
}

impl Gl {
    /// The context's one `Gl`. An error on a context that has one already (until that one
    /// is dropped): two would each skip binds the other had undone ([`Bound`]).
    pub fn load(ctx: &Rc<Context>) -> Result<Rc<Gl>, String> {
        if !ctx.claim_gl() {
            return Err("GL is loaded on this context already".to_string());
        }
        let egl = ctx.display().egl();
        let f = match Core::load(&|n| egl.gl_symbol(n)) {
            Ok(f) => f,
            Err(e) => {
                ctx.release_gl();
                return Err(e);
            }
        };
        let mut n: GLint = 0;
        // SAFETY: the context is current (Context::create_current); `n` is a valid
        // out-pointer for one integer.
        unsafe { (f.glGetIntegerv)(NUM_EXTENSIONS, &mut n) };
        let extensions: Vec<String> = (0..u32::try_from(n).unwrap_or(0))
            // SAFETY: the context is current; `i` < GL_NUM_EXTENSIONS; the result is a static
            // string or NULL.
            .map(|i| static_str(unsafe { (f.glGetStringi)(EXTENSIONS, i) }))
            .collect();
        let has = |e: &str| extensions.iter().any(|x| x == e);
        let image = if has("GL_OES_EGL_image") {
            ImageTarget::load(&|n| egl.proc_address(n)).ok()
        } else {
            None
        };
        let timer = if has("GL_EXT_disjoint_timer_query") {
            Timer::load(&|n| egl.proc_address(n)).ok()
        } else {
            None
        };
        let mut vao = 0;
        // SAFETY: the context is current; `vao` is a valid out-pointer for one name.
        unsafe { (f.glGenVertexArrays)(1, &mut vao) };
        Ok(Rc::new(Gl {
            f,
            image,
            timer,
            extensions,
            empty_vao: vao,
            bound: Bound::default(),
            _ctx: Rc::clone(ctx),
        }))
    }

    /// The context it is loaded on.
    #[allow(dead_code)] // Home's tests (ui/home)
    pub fn context(&self) -> &Rc<Context> {
        &self._ctx
    }

    /// `id` made the program in use, unless it is.
    fn use_program(&self, id: GLuint) {
        if self.bound.program.replace(id) != id {
            // SAFETY: current context; a program name of this context, or 0 (none).
            unsafe { (self.f.glUseProgram)(id) };
        }
    }

    /// Texture `id` bound to `target` of unit 0, unless it is.
    fn bind_texture(&self, target: GLenum, id: GLuint) {
        let bound = if target == TEXTURE_EXTERNAL_OES {
            &self.bound.texture_external
        } else {
            &self.bound.texture_2d
        };
        if bound.replace(id) != id {
            // SAFETY: current context; unit 0 (the only one this wrapper makes active) and
            // a texture name of this context, on the target it was made for.
            unsafe {
                (self.f.glActiveTexture)(TEXTURE0);
                (self.f.glBindTexture)(target, id);
            }
        }
    }

    /// Texture `id` is being deleted: GL binds none in its place where it was bound.
    fn forget_texture(&self, id: GLuint) {
        for bound in [&self.bound.texture_2d, &self.bound.texture_external] {
            if bound.get() == id {
                bound.set(0);
            }
        }
    }

    /// Vertex array `id` bound, unless it is.
    fn bind_vertex_array(&self, id: GLuint) {
        if self.bound.vertex_array.replace(id) != id {
            // SAFETY: current context; a vertex array name of this context, or 0 (none).
            unsafe { (self.f.glBindVertexArray)(id) };
        }
    }

    /// glGetString (VENDOR, RENDERER, VERSION, SHADING_LANGUAGE_VERSION).
    pub fn string(&self, name: GLenum) -> String {
        // SAFETY: current context (module doc); the result is a static string or NULL.
        static_str(unsafe { (self.f.glGetString)(name) })
    }

    pub fn integer(&self, name: GLenum) -> i32 {
        let mut v: GLint = 0;
        // SAFETY: current context; `v` is a valid out-pointer for one integer (every name
        // passed here has one value).
        unsafe { (self.f.glGetIntegerv)(name, &mut v) };
        v
    }

    pub fn extensions(&self) -> &[String] {
        &self.extensions
    }

    pub fn has(&self, extension: &str) -> bool {
        self.extensions.iter().any(|x| x == extension)
    }

    pub fn has_timer(&self) -> bool {
        self.timer.is_some()
    }

    pub fn has_image_target(&self) -> bool {
        self.image.is_some()
    }

    /// The first GL error since the last call, clearing the others.
    pub fn take_error(&self) -> Option<u32> {
        let mut first = None;
        for _ in 0..16 {
            // SAFETY: current context; no argument.
            let e = unsafe { (self.f.glGetError)() };
            if e == NO_ERROR {
                break;
            }
            first.get_or_insert(e);
        }
        first
    }

    pub fn clear(&self, rgba: [f32; 4]) {
        // SAFETY: current context; plain values.
        unsafe {
            (self.f.glClearColor)(rgba[0], rgba[1], rgba[2], rgba[3]);
            (self.f.glClear)(COLOR_BUFFER_BIT);
        }
    }

    /// Premultiplied-alpha blending on, or off.
    pub fn blend(&self, on: bool) {
        // SAFETY: current context; plain values.
        unsafe {
            if on {
                (self.f.glEnable)(BLEND);
                (self.f.glBlendFunc)(ONE, ONE_MINUS_SRC_ALPHA);
            } else {
                (self.f.glDisable)(BLEND);
            }
        }
    }

    /// Blending where what is drawn is added to `under` (0 to 1) times the colour that was
    /// there, whatever its own coverage: for a draw whose coverage is the same all over, so
    /// that what shows through it can be scaled once more in the same step. The target's
    /// alpha is blended as [`Gl::blend`] does. Ends at the next [`Gl::blend`].
    #[allow(dead_code)] // Home's (ui/home)
    pub fn blend_under(&self, under: f32) {
        let under = if under.is_finite() {
            under.clamp(0.0, 1.0)
        } else {
            0.0
        };
        // SAFETY: current context; plain values and enums of GLES 3.0 (GL clamps the blend
        // colour too).
        unsafe {
            (self.f.glEnable)(BLEND);
            (self.f.glBlendColor)(0.0, 0.0, 0.0, under);
            (self.f.glBlendFuncSeparate)(ONE, CONSTANT_ALPHA, ONE, ONE_MINUS_SRC_ALPHA);
        }
    }

    /// Draws (and clears) only within (x, y, width, height), window coordinates (pixel rows
    /// top-down here, shaders.rs); `None`: everywhere again.
    pub fn scissor(&self, rect: Option<(u32, u32, u32, u32)>) {
        let int = |v: u32| i32::try_from(v).unwrap_or(i32::MAX);
        // SAFETY: current context; plain values (a negative size is a GL error, and none is
        // passed).
        unsafe {
            match rect {
                Some((x, y, w, h)) => {
                    (self.f.glEnable)(SCISSOR_TEST);
                    (self.f.glScissor)(int(x), int(y), int(w), int(h));
                }
                None => (self.f.glDisable)(SCISSOR_TEST),
            }
        }
    }

    pub fn flush(&self) {
        // SAFETY: current context; no argument.
        unsafe { (self.f.glFlush)() };
    }

    /// One triangle over the whole viewport, positions from gl_VertexID: no vertex data read.
    pub fn draw_fullscreen(&self) {
        self.bind_vertex_array(self.empty_vao);
        // SAFETY: current context; the empty vertex array, bound, has no attribute enabled,
        // so the draw reads no buffer.
        unsafe { (self.f.glDrawArrays)(TRIANGLES, 0, 3) };
    }

    /// Whether the GPU's timer was disturbed since the last call (EXT_disjoint_timer_query:
    /// the results since then are not to be trusted).
    pub fn timer_disjoint(&self) -> bool {
        self.timer.is_some() && self.integer(GPU_DISJOINT_EXT) != 0
    }
}

impl Drop for Gl {
    fn drop(&mut self) {
        // SAFETY: current context (the context is dropped after this, as `_ctx` is a field);
        // one valid name.
        unsafe { (self.f.glDeleteVertexArrays)(1, &self.empty_vao) };
        self._ctx.release_gl();
    }
}

fn size_i32(v: u32) -> Result<i32, String> {
    i32::try_from(v).map_err(|_| format!("size {v} too large"))
}

/// A shader's or program's info log.
fn info_log(gl: &Gl, id: GLuint, program: bool) -> String {
    let mut len: GLint = 0;
    // SAFETY: current context; `len` is a valid out-pointer for one integer.
    unsafe {
        if program {
            (gl.f.glGetProgramiv)(id, INFO_LOG_LENGTH, &mut len);
        } else {
            (gl.f.glGetShaderiv)(id, INFO_LOG_LENGTH, &mut len);
        }
    }
    let cap = usize::try_from(len).unwrap_or(0).clamp(1, 16 * 1024);
    let mut buf = vec![0u8; cap];
    let mut written: GLsizei = 0;
    // SAFETY: current context; `buf` holds `cap` bytes (the size passed), `written` is a
    // valid out-pointer.
    unsafe {
        let p = buf.as_mut_ptr().cast::<c_char>();
        if program {
            (gl.f.glGetProgramInfoLog)(id, cap as GLsizei, &mut written, p);
        } else {
            (gl.f.glGetShaderInfoLog)(id, cap as GLsizei, &mut written, p);
        }
    }
    let n = usize::try_from(written).unwrap_or(0).min(cap);
    String::from_utf8_lossy(&buf[..n]).trim().to_string()
}

fn compile(gl: &Gl, kind: GLenum, source: &str) -> Result<GLuint, String> {
    let src = CString::new(source).map_err(|_| "a NUL in the shader source".to_string())?;
    // SAFETY: current context; plain value.
    let id = unsafe { (gl.f.glCreateShader)(kind) };
    if id == 0 {
        return Err("glCreateShader failed".to_string());
    }
    let ptr = src.as_ptr();
    let mut ok: GLint = 0;
    // SAFETY: current context; one source string, NUL-terminated (a NULL length array means
    // NUL-terminated) and alive for the call; `ok` is a valid out-pointer.
    unsafe {
        (gl.f.glShaderSource)(id, 1, &ptr, std::ptr::null());
        (gl.f.glCompileShader)(id);
        (gl.f.glGetShaderiv)(id, COMPILE_STATUS, &mut ok);
    }
    if ok == 0 {
        let log = info_log(gl, id, false);
        // SAFETY: current context; `id` is the shader just made.
        unsafe { (gl.f.glDeleteShader)(id) };
        let stage = if kind == VERTEX_SHADER {
            "vertex"
        } else {
            "fragment"
        };
        return Err(format!("{stage} shader: {log}"));
    }
    Ok(id)
}

/// A uniform's location (-1: none, which GL ignores).
#[derive(Clone, Copy, Debug)]
pub struct Uniform(GLint);

/// A linked program; its samplers all read texture unit 0.
pub struct Program {
    gl: Rc<Gl>,
    id: GLuint,
}

impl Program {
    pub fn build(gl: &Rc<Gl>, vs: &str, fs: &str, samplers: &[&str]) -> Result<Program, String> {
        let v = compile(gl, VERTEX_SHADER, vs)?;
        let f = match compile(gl, FRAGMENT_SHADER, fs) {
            Ok(f) => f,
            Err(e) => {
                // SAFETY: current context; `v` is the shader just made.
                unsafe { (gl.f.glDeleteShader)(v) };
                return Err(e);
            }
        };
        let mut ok: GLint = 0;
        // SAFETY: current context; `v` and `f` are shaders just made; deleting them after
        // the link only flags them (they go with the program); `ok` is a valid out-pointer.
        let id = unsafe {
            let id = (gl.f.glCreateProgram)();
            (gl.f.glAttachShader)(id, v);
            (gl.f.glAttachShader)(id, f);
            (gl.f.glLinkProgram)(id);
            (gl.f.glDeleteShader)(v);
            (gl.f.glDeleteShader)(f);
            (gl.f.glGetProgramiv)(id, LINK_STATUS, &mut ok);
            id
        };
        let program = Program {
            gl: Rc::clone(gl),
            id,
        };
        if ok == 0 {
            return Err(format!("link: {}", info_log(gl, id, true)));
        }
        program.bind();
        for s in samplers {
            program.set_int(program.uniform(s), 0);
        }
        Ok(program)
    }

    pub fn bind(&self) {
        self.gl.use_program(self.id);
    }

    pub fn uniform(&self, name: &str) -> Uniform {
        let Ok(name) = CString::new(name) else {
            return Uniform(-1);
        };
        // SAFETY: current context; `name` is NUL-terminated and alive for the call.
        Uniform(unsafe { (self.gl.f.glGetUniformLocation)(self.id, name.as_ptr()) })
    }

    /// These set a uniform of the program in use: `bind` first.
    pub fn set_int(&self, u: Uniform, v: i32) {
        // SAFETY: current context; plain values (a wrong location is a GL error).
        unsafe { (self.gl.f.glUniform1i)(u.0, v) };
    }

    pub fn set_float(&self, u: Uniform, v: f32) {
        // SAFETY: current context; plain values.
        unsafe { (self.gl.f.glUniform1f)(u.0, v) };
    }

    pub fn set_vec2(&self, u: Uniform, x: f32, y: f32) {
        // SAFETY: current context; plain values.
        unsafe { (self.gl.f.glUniform2f)(u.0, x, y) };
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        // a program in use is only marked for deletion: none is put in its place first, so
        // that what the wrapper remembers is what the context has
        if self.gl.bound.program.get() == self.id {
            self.gl.use_program(0);
        }
        // SAFETY: current context; the program's own name.
        unsafe { (self.gl.f.glDeleteProgram)(self.id) };
    }
}

/// The formats of the program's own textures (immutable storage, one level).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TexFormat {
    Rgba8,
    Rgba16f,
}

impl TexFormat {
    pub fn name(self) -> &'static str {
        match self {
            TexFormat::Rgba8 => "rgba8",
            TexFormat::Rgba16f => "rgba16f",
        }
    }
}

/// A 2D texture (or an external one, `GL_OES_EGL_image_external`), linear filtering,
/// clamped.
pub struct Texture {
    gl: Rc<Gl>,
    id: GLuint,
    target: GLenum,
    pub width: u32,
    pub height: u32,
    _image: Option<Rc<Image>>,
}

impl Texture {
    fn create(gl: &Rc<Gl>, size: (u32, u32), image: Option<Rc<Image>>) -> Texture {
        Texture::create_as(gl, TEXTURE_2D, size, image)
    }

    fn create_as(
        gl: &Rc<Gl>,
        target: GLenum,
        size: (u32, u32),
        image: Option<Rc<Image>>,
    ) -> Texture {
        let mut id = 0;
        // SAFETY: current context; `id` is a valid out-pointer for one name.
        unsafe { (gl.f.glGenTextures)(1, &mut id) };
        gl.bind_texture(target, id);
        Texture {
            gl: Rc::clone(gl),
            id,
            target,
            width: size.0,
            height: size.1,
            _image: image,
        }
    }

    fn params(&self) {
        // SAFETY: current context, the texture bound by `create` (through this context's
        // one `Gl`: `Bound`); plain values (linear
        // filtering and clamping are what an external texture allows too).
        unsafe {
            (self.gl.f.glTexParameteri)(self.target, TEXTURE_MIN_FILTER, LINEAR);
            (self.gl.f.glTexParameteri)(self.target, TEXTURE_MAG_FILTER, LINEAR);
            (self.gl.f.glTexParameteri)(self.target, TEXTURE_WRAP_S, CLAMP_TO_EDGE);
            (self.gl.f.glTexParameteri)(self.target, TEXTURE_WRAP_T, CLAMP_TO_EDGE);
        }
    }

    /// GPU memory of the driver's own layout (UIF on V3D), sampled at no extra cost.
    pub fn new(gl: &Rc<Gl>, size: (u32, u32), format: TexFormat) -> Result<Texture, String> {
        Texture::with_levels(gl, size, format, 1)
    }

    /// As [`Texture::new`], with `levels` levels of detail (at least 1): level 0 is drawn
    /// into, the others made from it by [`Texture::make_mipmaps`]. Its own filtering stays
    /// linear on level 0, so whatever samples it plainly is unchanged; a [`Sampler`] that asks
    /// for the levels reads them.
    pub fn with_levels(
        gl: &Rc<Gl>,
        size: (u32, u32),
        format: TexFormat,
        levels: u32,
    ) -> Result<Texture, String> {
        let (w, h) = (size_i32(size.0)?, size_i32(size.1)?);
        let levels = size_i32(levels.max(1))?;
        gl.take_error();
        let t = Texture::create(gl, size, None);
        let internal = match format {
            TexFormat::Rgba8 => RGBA8,
            TexFormat::Rgba16f => RGBA16F,
        };
        // SAFETY: current context, the texture bound; plain values.
        unsafe { (gl.f.glTexStorage2D)(TEXTURE_2D, levels, internal, w, h) };
        t.params();
        match gl.take_error() {
            None => Ok(t),
            Some(e) => Err(format!(
                "{} texture {}x{}: GL error {e:#06x}",
                format.name(),
                w,
                h
            )),
        }
    }

    /// An RGBA8 texture holding `rgba` (width x height x 4 bytes, rows top first).
    pub fn with_pixels(gl: &Rc<Gl>, size: (u32, u32), rgba: &[u8]) -> Result<Texture, String> {
        let need = size.0 as usize * size.1 as usize * 4;
        if rgba.len() != need {
            return Err(format!(
                "{} bytes for a {}x{} texture",
                rgba.len(),
                size.0,
                size.1
            ));
        }
        let t = Texture::new(gl, size, TexFormat::Rgba8)?;
        let (w, h) = (size_i32(size.0)?, size_i32(size.1)?);
        // SAFETY: current context, the texture bound by `new` (through this context's one
        // `Gl`: `Bound`); `rgba` holds w*h*4 bytes
        // (checked), which is what GL reads for RGBA/UNSIGNED_BYTE rows with alignment 1.
        unsafe {
            (gl.f.glPixelStorei)(UNPACK_ALIGNMENT, 1);
            (gl.f.glTexSubImage2D)(
                TEXTURE_2D,
                0,
                0,
                0,
                w,
                h,
                RGBA,
                UNSIGNED_BYTE,
                rgba.as_ptr().cast(),
            );
        }
        match gl.take_error() {
            None => Ok(t),
            Some(e) => Err(format!("texture upload: GL error {e:#06x}")),
        }
    }

    /// A texture over an EGLImage's buffer (for a linear dma-buf, V3D samples a copy it
    /// makes before every draw: the cost the readback step measures).
    pub fn from_image(gl: &Rc<Gl>, image: &Rc<Image>, size: (u32, u32)) -> Result<Texture, String> {
        let f = gl.image.as_ref().ok_or("no GL_OES_EGL_image")?;
        gl.take_error();
        let t = Texture::create(gl, size, Some(Rc::clone(image)));
        // SAFETY: current context, the texture bound; the image is live (held by the
        // texture).
        unsafe { (f.glEGLImageTargetTexture2DOES)(TEXTURE_2D, image.raw()) };
        t.params();
        match gl.take_error() {
            None => Ok(t),
            Some(e) => Err(format!("glEGLImageTargetTexture2DOES: GL error {e:#06x}")),
        }
    }

    /// An external texture over an EGLImage's buffer (`GL_OES_EGL_image_external`): what a
    /// YUV picture or a layout only the sampler reads (Broadcom's column layout) is sampled
    /// as, with `samplerExternalOES`, the driver converting it to RGB.
    #[allow(dead_code)] // the probe's (ui/probe), not the spike's
    pub fn external_from_image(
        gl: &Rc<Gl>,
        image: &Rc<Image>,
        size: (u32, u32),
    ) -> Result<Texture, String> {
        let f = gl.image.as_ref().ok_or("no GL_OES_EGL_image")?;
        if !gl.has("GL_OES_EGL_image_external") {
            return Err("no GL_OES_EGL_image_external".to_string());
        }
        gl.take_error();
        let t = Texture::create_as(gl, TEXTURE_EXTERNAL_OES, size, Some(Rc::clone(image)));
        // SAFETY: current context, the texture bound to the external target; the image is
        // live (held by the texture).
        unsafe { (f.glEGLImageTargetTexture2DOES)(TEXTURE_EXTERNAL_OES, image.raw()) };
        t.params();
        match gl.take_error() {
            None => Ok(t),
            Some(e) => Err(format!(
                "glEGLImageTargetTexture2DOES (external): GL error {e:#06x}"
            )),
        }
    }

    pub fn bind(&self) {
        self.gl.bind_texture(self.target, self.id);
    }
}

impl Texture {
    /// Its levels of detail made again from level 0 (a texture of [`Texture::with_levels`]).
    #[allow(dead_code)] // Home's (ui/home)
    pub fn make_mipmaps(&self) {
        self.bind();
        // SAFETY: current context, the texture bound on its own target; a plain value.
        unsafe { (self.gl.f.glGenerateMipmap)(self.target) };
    }
}

impl Drop for Texture {
    fn drop(&mut self) {
        // SAFETY: current context; one valid name.
        unsafe { (self.gl.f.glDeleteTextures)(1, &self.id) };
        self.gl.forget_texture(self.id);
    }
}

/// A sampler object for texture unit 0: what a draw reads a texture with while it is bound,
/// in place of the texture's own filtering. Unbound, the texture's own applies again.
#[allow(dead_code)] // Home's (ui/home)
pub struct Sampler {
    gl: Rc<Gl>,
    id: GLuint,
}

#[allow(dead_code)] // Home's (ui/home)
impl Sampler {
    /// Linear within and between levels of detail (trilinear), clamped at the edges: for a
    /// texture of [`Texture::with_levels`] whose levels are made.
    pub fn trilinear(gl: &Rc<Gl>) -> Sampler {
        let mut id = 0;
        // SAFETY: current context; `id` is a valid out-pointer for one name; then plain
        // values on that name.
        unsafe {
            (gl.f.glGenSamplers)(1, &mut id);
            (gl.f.glSamplerParameteri)(id, TEXTURE_MIN_FILTER, LINEAR_MIPMAP_LINEAR);
            (gl.f.glSamplerParameteri)(id, TEXTURE_MAG_FILTER, LINEAR);
            (gl.f.glSamplerParameteri)(id, TEXTURE_WRAP_S, CLAMP_TO_EDGE);
            (gl.f.glSamplerParameteri)(id, TEXTURE_WRAP_T, CLAMP_TO_EDGE);
        }
        Sampler {
            gl: Rc::clone(gl),
            id,
        }
    }

    /// Bound to unit 0 (`bound` true) or taken off it.
    pub fn bind(&self, bound: bool) {
        // SAFETY: current context; unit 0 and the sampler's own name, or 0 (none).
        unsafe { (self.gl.f.glBindSampler)(0, if bound { self.id } else { 0 }) };
    }

    fn delete(&self) {
        // SAFETY: current context; one valid name (GL unbinds it from a unit it is on).
        unsafe { (self.gl.f.glDeleteSamplers)(1, &self.id) };
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.delete();
    }
}

/// A renderbuffer over an EGLImage's buffer: a render target that is never sampled.
pub struct Renderbuffer {
    gl: Rc<Gl>,
    id: GLuint,
    _image: Rc<Image>,
}

impl Renderbuffer {
    pub fn from_image(gl: &Rc<Gl>, image: &Rc<Image>) -> Result<Renderbuffer, String> {
        let f = gl.image.as_ref().ok_or("no GL_OES_EGL_image")?;
        gl.take_error();
        let mut id = 0;
        // SAFETY: current context; `id` is a valid out-pointer for one name; the image is
        // live (held by the renderbuffer).
        unsafe {
            (gl.f.glGenRenderbuffers)(1, &mut id);
            (gl.f.glBindRenderbuffer)(RENDERBUFFER, id);
            (f.glEGLImageTargetRenderbufferStorageOES)(RENDERBUFFER, image.raw());
        }
        let rb = Renderbuffer {
            gl: Rc::clone(gl),
            id,
            _image: Rc::clone(image),
        };
        match gl.take_error() {
            None => Ok(rb),
            Some(e) => Err(format!(
                "glEGLImageTargetRenderbufferStorageOES: GL error {e:#06x}"
            )),
        }
    }
}

impl Drop for Renderbuffer {
    fn drop(&mut self) {
        // SAFETY: current context; one valid name.
        unsafe { (self.gl.f.glDeleteRenderbuffers)(1, &self.id) };
    }
}

/// A framebuffer with one color attachment.
pub struct Framebuffer {
    gl: Rc<Gl>,
    id: GLuint,
    pub width: u32,
    pub height: u32,
}

impl Framebuffer {
    fn create(gl: &Rc<Gl>, size: (u32, u32)) -> Framebuffer {
        let mut id = 0;
        // SAFETY: current context; `id` is a valid out-pointer for one name.
        unsafe {
            (gl.f.glGenFramebuffers)(1, &mut id);
            (gl.f.glBindFramebuffer)(FRAMEBUFFER, id);
        }
        Framebuffer {
            gl: Rc::clone(gl),
            id,
            width: size.0,
            height: size.1,
        }
    }

    fn complete(self) -> Result<Framebuffer, String> {
        // SAFETY: current context, the framebuffer bound by `create`.
        let status = unsafe { (self.gl.f.glCheckFramebufferStatus)(FRAMEBUFFER) };
        if status == FRAMEBUFFER_COMPLETE {
            Ok(self)
        } else {
            Err(format!("framebuffer incomplete: {status:#06x}"))
        }
    }

    pub fn of_texture(gl: &Rc<Gl>, tex: &Texture) -> Result<Framebuffer, String> {
        let fb = Framebuffer::create(gl, (tex.width, tex.height));
        // SAFETY: current context, the framebuffer bound; the texture's own name, level 0.
        unsafe {
            (gl.f.glFramebufferTexture2D)(FRAMEBUFFER, COLOR_ATTACHMENT0, TEXTURE_2D, tex.id, 0)
        };
        fb.complete()
    }

    pub fn of_renderbuffer(
        gl: &Rc<Gl>,
        rb: &Renderbuffer,
        size: (u32, u32),
    ) -> Result<Framebuffer, String> {
        let fb = Framebuffer::create(gl, size);
        // SAFETY: current context, the framebuffer bound; the renderbuffer's own name.
        unsafe {
            (gl.f.glFramebufferRenderbuffer)(FRAMEBUFFER, COLOR_ATTACHMENT0, RENDERBUFFER, rb.id)
        };
        fb.complete()
    }

    /// Draws go here, over all of it.
    pub fn bind(&self) {
        let (w, h) = (
            i32::try_from(self.width).unwrap_or(0),
            i32::try_from(self.height).unwrap_or(0),
        );
        // SAFETY: current context; the framebuffer's own name; plain values.
        unsafe {
            (self.gl.f.glBindFramebuffer)(FRAMEBUFFER, self.id);
            (self.gl.f.glViewport)(0, 0, w, h);
        }
    }

    /// Binds it, its contents declared undefined (glInvalidateFramebuffer): a tiler then
    /// neither loads nor clears it before drawing, and draws only touch what they cover
    /// (with a scissor, V3D renders only the tiles under it: Mesa's v3dx_rcl.c).
    pub fn bind_invalidated(&self) {
        self.bind();
        let attachments = [COLOR_ATTACHMENT0];
        // SAFETY: current context, this framebuffer bound; `attachments` holds the one
        // enum the count says and is alive for the call (GL reads it there).
        unsafe { (self.gl.f.glInvalidateFramebuffer)(FRAMEBUFFER, 1, attachments.as_ptr()) };
    }
}

impl Drop for Framebuffer {
    fn drop(&mut self) {
        // SAFETY: current context; one valid name.
        unsafe { (self.gl.f.glDeleteFramebuffers)(1, &self.id) };
    }
}

/// A vertex buffer of f32 vertices with a fixed layout, drawn as triangles.
pub struct Mesh {
    gl: Rc<Gl>,
    vao: GLuint,
    vbo: GLuint,
    stride: usize,
    vertices: GLsizei,
}

impl Mesh {
    /// `attribs`: (location, number of floats), in order; each vertex is their sum.
    pub fn new(gl: &Rc<Gl>, attribs: &[(u32, i32)]) -> Mesh {
        let stride: usize = attribs.iter().map(|a| a.1.max(0) as usize).sum();
        let (mut vao, mut vbo) = (0, 0);
        // SAFETY: current context; `vao` and `vbo` are valid out-pointers for one name each.
        unsafe {
            (gl.f.glGenVertexArrays)(1, &mut vao);
            (gl.f.glGenBuffers)(1, &mut vbo);
        }
        gl.bind_vertex_array(vao);
        // SAFETY: current context; the buffer name just made.
        unsafe { (gl.f.glBindBuffer)(ARRAY_BUFFER, vbo) };
        let mut offset = 0usize;
        for &(loc, n) in attribs {
            // SAFETY: current context, this mesh's array and buffer bound; the "pointer" is
            // a byte offset into the bound buffer, as GLES 3 takes it with a buffer bound.
            unsafe {
                (gl.f.glEnableVertexAttribArray)(loc);
                (gl.f.glVertexAttribPointer)(
                    loc,
                    n,
                    FLOAT,
                    0,
                    (stride * 4) as GLsizei,
                    (offset * 4) as *const c_void,
                );
            }
            offset += n.max(0) as usize;
        }
        Mesh {
            gl: Rc::clone(gl),
            vao,
            vbo,
            stride,
            vertices: 0,
        }
    }

    /// Replaces the vertices; a partial vertex at the end is not drawn.
    pub fn upload(&mut self, data: &[f32]) {
        let bytes = std::mem::size_of_val(data);
        // SAFETY: current context; `data` holds `bytes` bytes, alive for the call (GL copies).
        unsafe {
            (self.gl.f.glBindBuffer)(ARRAY_BUFFER, self.vbo);
            (self.gl.f.glBufferData)(
                ARRAY_BUFFER,
                bytes as GLsizeiptr,
                data.as_ptr().cast(),
                STREAM_DRAW,
            );
        }
        self.vertices = data
            .len()
            .checked_div(self.stride)
            .and_then(|n| GLsizei::try_from(n).ok())
            .unwrap_or(0);
    }

    pub fn draw(&self) {
        if self.vertices == 0 {
            return;
        }
        self.gl.bind_vertex_array(self.vao);
        // SAFETY: current context; the mesh's array is the one bound (the line above; the
        // bind is skipped only where this context's one `Gl` bound it last: `Bound`) and
        // reads only its own buffer, which holds at least `vertices` whole vertices of
        // `stride` floats (upload), so no attribute of any drawn vertex lies past its end.
        unsafe { (self.gl.f.glDrawArrays)(TRIANGLES, 0, self.vertices) };
    }

    /// Draws `count` of the uploaded vertices from the `first` on (several draws' vertices
    /// in one buffer); nothing where they are not all there.
    #[allow(dead_code)] // Home's (ui/home)
    pub fn draw_range(&self, first: usize, count: usize) {
        let (Ok(first), Ok(count)) = (GLint::try_from(first), GLsizei::try_from(count)) else {
            return;
        };
        if count == 0
            || first
                .checked_add(count)
                .is_none_or(|end| end > self.vertices)
        {
            return;
        }
        self.gl.bind_vertex_array(self.vao);
        // SAFETY: current context; the mesh's array is the one bound (the line above; the
        // bind is skipped only where this context's one `Gl` bound it last: `Bound`) and
        // reads only its own buffer, which holds `vertices` whole vertices (upload), and
        // `first + count` is within them (checked above), so no attribute of any drawn
        // vertex lies past its end.
        unsafe { (self.gl.f.glDrawArrays)(TRIANGLES, first, count) };
    }
}

impl Drop for Mesh {
    fn drop(&mut self) {
        // SAFETY: current context; one valid name each.
        unsafe {
            (self.gl.f.glDeleteVertexArrays)(1, &self.vao);
            (self.gl.f.glDeleteBuffers)(1, &self.vbo);
        }
        // GL binds no vertex array in place of a bound one that is deleted
        if self.gl.bound.vertex_array.get() == self.vao {
            self.gl.bound.vertex_array.set(0);
        }
    }
}

/// A GPU time query (GL_TIME_ELAPSED_EXT).
pub struct Query {
    gl: Rc<Gl>,
    id: GLuint,
}

impl Query {
    /// None without GL_EXT_disjoint_timer_query.
    pub fn new(gl: &Rc<Gl>) -> Option<Query> {
        gl.timer.as_ref()?;
        let mut id = 0;
        // SAFETY: current context; `id` is a valid out-pointer for one name.
        unsafe { (gl.f.glGenQueries)(1, &mut id) };
        Some(Query {
            gl: Rc::clone(gl),
            id,
        })
    }

    pub fn begin(&self) {
        // SAFETY: current context; plain values.
        unsafe { (self.gl.f.glBeginQuery)(TIME_ELAPSED_EXT, self.id) };
    }

    pub fn end(&self) {
        // SAFETY: current context; plain value.
        unsafe { (self.gl.f.glEndQuery)(TIME_ELAPSED_EXT) };
    }

    /// The GPU time in ns once known; never waits.
    pub fn result_ns(&self) -> Option<u64> {
        let timer = self.gl.timer.as_ref()?;
        let mut available: GLuint = 0;
        // SAFETY: current context; `available` is a valid out-pointer for one value.
        unsafe { (self.gl.f.glGetQueryObjectuiv)(self.id, QUERY_RESULT_AVAILABLE, &mut available) };
        if available == 0 {
            return None;
        }
        let mut ns: u64 = 0;
        // SAFETY: current context; `ns` is a valid out-pointer for one u64; the result is
        // available (above), so GL doesn't wait.
        unsafe { (timer.glGetQueryObjectui64vEXT)(self.id, QUERY_RESULT, &mut ns) };
        Some(ns)
    }
}

impl Drop for Query {
    fn drop(&mut self) {
        // SAFETY: current context; one valid name.
        unsafe { (self.gl.f.glDeleteQueries)(1, &self.id) };
    }
}
