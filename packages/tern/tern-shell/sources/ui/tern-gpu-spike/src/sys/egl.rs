// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Binding module: EGL 1.5 (Mesa's libEGL, opened at run time), with the extensions ADR-0012
//! relies on: a display on GBM (`EGL_KHR_platform_gbm`) or surfaceless
//! (`EGL_MESA_platform_surfaceless`), a context with no config and no surface
//! (`EGL_KHR_no_config_context`, `EGL_KHR_surfaceless_context`), dma-buf import as an
//! EGLImage (`EGL_EXT_image_dma_buf_import`, `_modifiers`), and a GPU fence as a sync_file
//! fd (`EGL_ANDROID_native_fence_sync`). Constants and prototypes: `EGL/egl.h` and
//! `EGL/eglext.h` as Mesa 26.3.1 installs them.
//!
//! The context is made current on the thread that creates it, the main thread, and stays
//! current until dropped; one at a time ([`Context::create_current`]).

use std::cell::Cell;
use std::ffi::{CStr, c_char, c_void};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::ptr::{self, NonNull};
use std::rc::Rc;

use super::dl::Library;
use super::gbm;
use super::gl::Gl;

type EGLint = i32;
type EGLenum = u32;
type EGLBoolean = u32;
type EGLAttrib = isize;
type EGLDisplay = *mut c_void;
type EGLConfig = *mut c_void;
type EGLContext = *mut c_void;
type EGLSurface = *mut c_void;
type EGLImage = *mut c_void;
type EGLSync = *mut c_void;

const EGL_TRUE: EGLBoolean = 1;
const EGL_NONE: EGLint = 0x3038;
pub const EGL_VENDOR: EGLint = 0x3053;
pub const EGL_VERSION: EGLint = 0x3054;
pub const EGL_EXTENSIONS: EGLint = 0x3055;
pub const EGL_CLIENT_APIS: EGLint = 0x308D;
const EGL_WIDTH: EGLint = 0x3057;
const EGL_HEIGHT: EGLint = 0x3056;
const EGL_OPENGL_ES_API: EGLenum = 0x30A0;
const EGL_CONTEXT_MAJOR_VERSION: EGLint = 0x3098;
const EGL_PLATFORM_GBM_KHR: EGLenum = 0x31D7;
const EGL_PLATFORM_SURFACELESS_MESA: EGLenum = 0x31DD;
const EGL_LINUX_DMA_BUF_EXT: EGLenum = 0x3270;
const EGL_LINUX_DRM_FOURCC_EXT: EGLint = 0x3271;
const EGL_DMA_BUF_PLANE0_FD_EXT: EGLint = 0x3272;
const EGL_DMA_BUF_PLANE0_OFFSET_EXT: EGLint = 0x3273;
const EGL_DMA_BUF_PLANE0_PITCH_EXT: EGLint = 0x3274;
const EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT: EGLint = 0x3443;
const EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT: EGLint = 0x3444;
const EGL_SYNC_NATIVE_FENCE_ANDROID: EGLenum = 0x3144;
const EGL_SYNC_NATIVE_FENCE_FD_ANDROID: EGLint = 0x3145;
const EGL_NO_NATIVE_FENCE_FD_ANDROID: EGLint = -1;

functions! {
    /// EGL 1.5's core (EGL/egl.h), from libEGL.so.1.
    struct Core {
        eglGetError = c"eglGetError": fn() -> EGLint;
        eglQueryString = c"eglQueryString": fn(EGLDisplay, EGLint) -> *const c_char;
        eglGetPlatformDisplay = c"eglGetPlatformDisplay":
            fn(EGLenum, *mut c_void, *const EGLAttrib) -> EGLDisplay;
        eglInitialize = c"eglInitialize": fn(EGLDisplay, *mut EGLint, *mut EGLint) -> EGLBoolean;
        eglTerminate = c"eglTerminate": fn(EGLDisplay) -> EGLBoolean;
        eglBindAPI = c"eglBindAPI": fn(EGLenum) -> EGLBoolean;
        eglCreateContext = c"eglCreateContext":
            fn(EGLDisplay, EGLConfig, EGLContext, *const EGLint) -> EGLContext;
        eglDestroyContext = c"eglDestroyContext": fn(EGLDisplay, EGLContext) -> EGLBoolean;
        eglMakeCurrent = c"eglMakeCurrent":
            fn(EGLDisplay, EGLSurface, EGLSurface, EGLContext) -> EGLBoolean;
        // returns a function pointer (__eglMustCastToProperFunctionPointerType), the same
        // size and register as a data pointer
        eglGetProcAddress = c"eglGetProcAddress": fn(*const c_char) -> *mut c_void;
    }
}

functions! {
    /// EGL_KHR_image_base (EGL/eglext.h).
    struct ImageFns {
        eglCreateImageKHR = c"eglCreateImageKHR":
            fn(EGLDisplay, EGLContext, EGLenum, *mut c_void, *const EGLint) -> EGLImage;
        eglDestroyImageKHR = c"eglDestroyImageKHR": fn(EGLDisplay, EGLImage) -> EGLBoolean;
    }
}

functions! {
    /// EGL_KHR_fence_sync and EGL_ANDROID_native_fence_sync (EGL/eglext.h).
    struct FenceFns {
        eglCreateSyncKHR = c"eglCreateSyncKHR": fn(EGLDisplay, EGLenum, *const EGLint) -> EGLSync;
        eglDestroySyncKHR = c"eglDestroySyncKHR": fn(EGLDisplay, EGLSync) -> EGLBoolean;
        eglDupNativeFenceFDANDROID = c"eglDupNativeFenceFDANDROID": fn(EGLDisplay, EGLSync) -> EGLint;
    }
}

/// Mesa's libEGL and libGLESv2, open, with EGL's functions.
pub struct Egl {
    core: Core,
    image: Option<ImageFns>,
    fence: Option<FenceFns>,
    egl: Library,
    gles: Library,
}

impl Egl {
    pub fn load() -> Result<Rc<Egl>, String> {
        let egl = Library::open(c"libEGL.so.1")?;
        let gles = Library::open(c"libGLESv2.so.2")?;
        let core = Core::load(&|n| egl.symbol(n))?;
        let gpa = core.eglGetProcAddress;
        let find = |n: &CStr| {
            egl.symbol(n).or_else(|| {
                // SAFETY: eglGetProcAddress takes a NUL-terminated name and only looks it up.
                NonNull::new(unsafe { gpa(n.as_ptr()) })
            })
        };
        let image = ImageFns::load(&find).ok();
        let fence = FenceFns::load(&find).ok();
        Ok(Rc::new(Egl {
            core,
            image,
            fence,
            egl,
            gles,
        }))
    }

    /// A GLES function: libGLESv2's export (the core), else eglGetProcAddress (extensions).
    pub(super) fn gl_symbol(&self, name: &CStr) -> Option<NonNull<c_void>> {
        self.gles.symbol(name).or_else(|| self.proc_address(name))
    }

    /// An extension function by eglGetProcAddress (non-null for any name with Mesa: check
    /// the extension string before calling it).
    pub(super) fn proc_address(&self, name: &CStr) -> Option<NonNull<c_void>> {
        // SAFETY: eglGetProcAddress takes a NUL-terminated name and only looks it up.
        NonNull::new(unsafe { (self.core.eglGetProcAddress)(name.as_ptr()) })
            .or_else(|| self.egl.symbol(name))
    }

    /// The client extensions (EGL_EXT_client_extensions: with no display).
    pub fn client_extensions(&self) -> String {
        // SAFETY: EGL_NO_DISPLAY with EGL_EXTENSIONS is the client-extension query; the
        // result is NULL or a static NUL-terminated string.
        let p = unsafe { (self.core.eglQueryString)(ptr::null_mut(), EGL_EXTENSIONS) };
        static_str(p)
    }

    /// The last EGL error on this thread, by name.
    fn error(&self) -> String {
        // SAFETY: eglGetError takes nothing and reads this thread's error.
        let code = unsafe { (self.core.eglGetError)() };
        error_name(code)
    }
}

/// A NUL-terminated static string from EGL or GL, copied, or empty for NULL.
pub(super) fn static_str(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: `p` is non-null and points at a NUL-terminated string the library keeps for
    // the display's (or context's) life; it is copied at once.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

/// EGL's error codes (egl.h, 0x3000-0x300E) by name.
pub fn error_name(code: i32) -> String {
    const NAMES: [&str; 15] = [
        "EGL_SUCCESS",
        "EGL_NOT_INITIALIZED",
        "EGL_BAD_ACCESS",
        "EGL_BAD_ALLOC",
        "EGL_BAD_ATTRIBUTE",
        "EGL_BAD_CONFIG",
        "EGL_BAD_CONTEXT",
        "EGL_BAD_CURRENT_SURFACE",
        "EGL_BAD_DISPLAY",
        "EGL_BAD_MATCH",
        "EGL_BAD_NATIVE_PIXMAP",
        "EGL_BAD_NATIVE_WINDOW",
        "EGL_BAD_PARAMETER",
        "EGL_BAD_SURFACE",
        "EGL_CONTEXT_LOST",
    ];
    match usize::try_from(code - 0x3000)
        .ok()
        .and_then(|i| NAMES.get(i))
    {
        Some(name) => (*name).to_string(),
        None => format!("EGL error {code:#06x}"),
    }
}

/// Whether the space-separated `list` holds the token `name`.
pub fn has_token(list: &str, name: &str) -> bool {
    list.split_ascii_whitespace().any(|t| t == name)
}

/// An initialised EGL display. Terminated on drop, after every context and image of it (they
/// hold it).
pub struct Display {
    egl: Rc<Egl>,
    dpy: NonNull<c_void>,
    pub version: (i32, i32),
    extensions: String,
    _gbm: Option<Rc<gbm::Device>>,
}

impl Display {
    /// The display on a GBM device (on the KMS card: Mesa's render-only path).
    pub fn gbm(egl: &Rc<Egl>, device: &Rc<gbm::Device>) -> Result<Rc<Display>, String> {
        Display::init(
            egl,
            EGL_PLATFORM_GBM_KHR,
            device.raw(),
            Some(Rc::clone(device)),
        )
    }

    /// The surfaceless display (Mesa's first render node: v3d's on the Pi 5).
    pub fn surfaceless(egl: &Rc<Egl>) -> Result<Rc<Display>, String> {
        Display::init(egl, EGL_PLATFORM_SURFACELESS_MESA, ptr::null_mut(), None)
    }

    fn init(
        egl: &Rc<Egl>,
        platform: EGLenum,
        native: *mut c_void,
        keep: Option<Rc<gbm::Device>>,
    ) -> Result<Rc<Display>, String> {
        // SAFETY: `platform` is one of the two platforms above, `native` is NULL (surfaceless)
        // or a live gbm_device that `keep` holds for the display's life, and the attribute
        // list is NULL (none).
        let dpy = unsafe { (egl.core.eglGetPlatformDisplay)(platform, native, ptr::null()) };
        let dpy =
            NonNull::new(dpy).ok_or_else(|| format!("eglGetPlatformDisplay: {}", egl.error()))?;
        let (mut major, mut minor) = (0, 0);
        // SAFETY: `dpy` came from eglGetPlatformDisplay; major and minor are valid
        // out-pointers for the call.
        let ok = unsafe { (egl.core.eglInitialize)(dpy.as_ptr(), &mut major, &mut minor) };
        if ok != EGL_TRUE {
            return Err(format!("eglInitialize: {}", egl.error()));
        }
        let mut d = Display {
            egl: Rc::clone(egl),
            dpy,
            version: (major, minor),
            extensions: String::new(),
            _gbm: keep,
        };
        d.extensions = d.string(EGL_EXTENSIONS);
        Ok(Rc::new(d))
    }

    pub fn egl(&self) -> &Rc<Egl> {
        &self.egl
    }

    /// eglQueryString on this display (EGL_VENDOR, EGL_VERSION, EGL_EXTENSIONS, ...).
    pub fn string(&self, name: EGLint) -> String {
        // SAFETY: the display is initialised; the result is NULL or a NUL-terminated string
        // valid while it is.
        let p = unsafe { (self.egl.core.eglQueryString)(self.dpy.as_ptr(), name) };
        static_str(p)
    }

    pub fn has(&self, extension: &str) -> bool {
        has_token(&self.extensions, extension)
    }

    /// Imports one plane of a dma-buf (`fd`, linear unless `modifier` says otherwise) as an
    /// EGLImage. EGL takes its own reference to the buffer; the fd can be closed after.
    pub fn import_dmabuf(
        self: &Rc<Self>,
        fd: BorrowedFd<'_>,
        size: (u32, u32),
        fourcc: u32,
        pitch: u32,
        modifier: Option<u64>,
    ) -> Result<Image, String> {
        if !self.has("EGL_EXT_image_dma_buf_import") {
            return Err("no EGL_EXT_image_dma_buf_import".to_string());
        }
        let f = self
            .egl
            .image
            .as_ref()
            .ok_or("no EGL_KHR_image_base functions")?;
        let int = |v: u32| EGLint::from_ne_bytes(v.to_ne_bytes());
        let mut attribs = vec![
            EGL_WIDTH,
            int(size.0),
            EGL_HEIGHT,
            int(size.1),
            EGL_LINUX_DRM_FOURCC_EXT,
            int(fourcc),
            EGL_DMA_BUF_PLANE0_FD_EXT,
            fd.as_raw_fd(),
            EGL_DMA_BUF_PLANE0_OFFSET_EXT,
            0,
            EGL_DMA_BUF_PLANE0_PITCH_EXT,
            int(pitch),
        ];
        if let Some(m) = modifier.filter(|_| self.has("EGL_EXT_image_dma_buf_import_modifiers")) {
            attribs.extend([
                EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT,
                int(m as u32),
                EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT,
                int((m >> 32) as u32),
            ]);
        }
        attribs.push(EGL_NONE);
        // SAFETY: the display is initialised; EGL_LINUX_DMA_BUF_EXT takes EGL_NO_CONTEXT and
        // a NULL buffer (EGL_EXT_image_dma_buf_import); the attribute list ends in EGL_NONE
        // and outlives the call; the fd is borrowed, so open for the call.
        let image = unsafe {
            (f.eglCreateImageKHR)(
                self.dpy.as_ptr(),
                ptr::null_mut(),
                EGL_LINUX_DMA_BUF_EXT,
                ptr::null_mut(),
                attribs.as_ptr(),
            )
        };
        let image = NonNull::new(image)
            .ok_or_else(|| format!("eglCreateImageKHR: {}", self.egl.error()))?;
        Ok(Image {
            display: Rc::clone(self),
            image,
        })
    }

    /// A sync_file fd that signals when the GL commands issued so far on the current context
    /// (`gl`'s, of this display) have finished; the commands are flushed to the GPU.
    pub fn fence(&self, gl: &Gl) -> Result<OwnedFd, String> {
        if !self.has("EGL_ANDROID_native_fence_sync") {
            return Err("no EGL_ANDROID_native_fence_sync".to_string());
        }
        let f = self.egl.fence.as_ref().ok_or("no EGL fence functions")?;
        let attribs = [
            EGL_SYNC_NATIVE_FENCE_FD_ANDROID,
            EGL_NO_NATIVE_FENCE_FD_ANDROID,
            EGL_NONE,
        ];
        // SAFETY: the display is initialised and a context of it is current on this thread
        // (`gl` exists only while one is); the attribute list ends in EGL_NONE and outlives
        // the call.
        let sync = unsafe {
            (f.eglCreateSyncKHR)(
                self.dpy.as_ptr(),
                EGL_SYNC_NATIVE_FENCE_ANDROID,
                attribs.as_ptr(),
            )
        };
        if sync.is_null() {
            return Err(format!("eglCreateSyncKHR: {}", self.egl.error()));
        }
        // the fence's fd exists once the commands are flushed (EGL_ANDROID_native_fence_sync)
        gl.flush();
        // SAFETY: `sync` is a live native-fence sync of this display, flushed above.
        let fd = unsafe { (f.eglDupNativeFenceFDANDROID)(self.dpy.as_ptr(), sync) };
        // SAFETY: `sync` is live and not used after this call.
        unsafe { (f.eglDestroySyncKHR)(self.dpy.as_ptr(), sync) };
        if fd < 0 {
            return Err(format!("eglDupNativeFenceFDANDROID: {}", self.egl.error()));
        }
        // SAFETY: eglDupNativeFenceFDANDROID returns a new fd that the caller owns and must
        // close (EGL_ANDROID_native_fence_sync).
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        // SAFETY: the display was initialised; nothing of it is in use any more (contexts and
        // images hold the display, so they are gone).
        unsafe { (self.egl.core.eglTerminate)(self.dpy.as_ptr()) };
    }
}

thread_local! {
    /// Whether a context of the program's is current on this thread.
    static CURRENT: Cell<bool> = const { Cell::new(false) };
}

/// A GLES 3 context with no config and no surface, current on the main thread from creation
/// to drop. One at a time, so every GL call reaches the context its objects belong to.
pub struct Context {
    display: Rc<Display>,
    ctx: NonNull<c_void>,
}

impl Context {
    pub fn create_current(display: &Rc<Display>) -> Result<Rc<Context>, String> {
        if CURRENT.get() {
            return Err("another context is current on this thread".to_string());
        }
        for ext in ["EGL_KHR_surfaceless_context", "EGL_KHR_no_config_context"] {
            if !display.has(ext) {
                return Err(format!("no {ext}"));
            }
        }
        let core = &display.egl.core;
        // SAFETY: eglBindAPI takes an enum and sets this thread's API.
        if unsafe { (core.eglBindAPI)(EGL_OPENGL_ES_API) } != EGL_TRUE {
            return Err(format!("eglBindAPI: {}", display.egl.error()));
        }
        let attribs = [EGL_CONTEXT_MAJOR_VERSION, 3, EGL_NONE];
        // SAFETY: the display is initialised; EGL_NO_CONFIG_KHR (NULL) is allowed by
        // EGL_KHR_no_config_context (checked), no share context, and the attribute list ends
        // in EGL_NONE and outlives the call.
        let ctx = unsafe {
            (core.eglCreateContext)(
                display.dpy.as_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
                attribs.as_ptr(),
            )
        };
        let ctx = NonNull::new(ctx)
            .ok_or_else(|| format!("eglCreateContext: {}", display.egl.error()))?;
        // SAFETY: `ctx` is a live context of this display; no surfaces, as
        // EGL_KHR_surfaceless_context (checked) allows.
        let ok = unsafe {
            (core.eglMakeCurrent)(
                display.dpy.as_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
                ctx.as_ptr(),
            )
        };
        if ok != EGL_TRUE {
            let e = display.egl.error();
            // SAFETY: `ctx` is live, never made current, and not used after.
            unsafe { (core.eglDestroyContext)(display.dpy.as_ptr(), ctx.as_ptr()) };
            return Err(format!("eglMakeCurrent: {e}"));
        }
        CURRENT.set(true);
        Ok(Rc::new(Context {
            display: Rc::clone(display),
            ctx,
        }))
    }

    pub fn display(&self) -> &Rc<Display> {
        &self.display
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        let core = &self.display.egl.core;
        let dpy = self.display.dpy.as_ptr();
        // SAFETY: the context is current on this thread (it never leaves it: Rc is not Send);
        // releasing it and then destroying it is the documented order, and nothing uses it
        // after (GL objects hold the context through Gl, so they are gone).
        unsafe {
            (core.eglMakeCurrent)(dpy, ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
            (core.eglDestroyContext)(dpy, self.ctx.as_ptr());
        }
        CURRENT.set(false);
    }
}

/// An EGLImage of a dma-buf; destroyed on drop (GL objects made from it keep the buffer).
pub struct Image {
    display: Rc<Display>,
    image: NonNull<c_void>,
}

impl Image {
    pub(super) fn raw(&self) -> *mut c_void {
        self.image.as_ptr()
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        if let Some(f) = self.display.egl.image.as_ref() {
            // SAFETY: the image is live, of this display, and not used after.
            unsafe { (f.eglDestroyImageKHR)(self.display.dpy.as_ptr(), self.image.as_ptr()) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_named() {
        assert_eq!(error_name(0x3000), "EGL_SUCCESS");
        assert_eq!(error_name(0x3003), "EGL_BAD_ALLOC");
        assert_eq!(error_name(0x300E), "EGL_CONTEXT_LOST");
        assert_eq!(error_name(0x300F), "EGL error 0x300f");
        assert_eq!(error_name(0), "EGL error 0x0000");
    }

    #[test]
    fn extension_tokens_match_whole() {
        let list = "EGL_KHR_fence_sync EGL_KHR_image_base EGL_EXT_image_dma_buf_import_modifiers";
        assert!(has_token(list, "EGL_KHR_fence_sync"));
        assert!(!has_token(list, "EGL_EXT_image_dma_buf_import"));
        assert!(!has_token("", "EGL_KHR_fence_sync"));
    }
}
