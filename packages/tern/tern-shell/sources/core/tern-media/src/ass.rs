// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Binding module: libass, through csrc/assshim.c (Pi only). The text renderer
//! ([`AssText`]) every text subtitle format goes through: one library and renderer per
//! player ([`Engine`], lent to one file at a time), a track per stream.
//!
//! Fonts: Liberation Sans (in every image) by path as the default for every family, no
//! font provider (no fontconfig scan); a file's own fonts (Matroska attachments, already in
//! memory) added for its ASS streams. libass reads memory fonts only when its renderer is
//! made, so the renderer is made again when a file brings fonts or the one before had some.
//!
//! The images libass gives are blended in tern-core ([`blend_ass`]), each colour mapped for
//! the output first.

use std::ffi::{CStr, CString, c_char, c_int};
use std::ptr;
use std::sync::{Arc, Mutex};

use tern_core::subtitle::{
    AssImage, ColourMap, FontFile, MAX_PICTURE, Rendered, TextEvent, TextLayout, TextRenderer,
    ass_bounds, blend_ass,
};

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("media: {}", format!($($arg)*)) };
}

/// The default font, and the family libass knows it by.
const FONT: &CStr = c"/usr/share/fonts/liberation/LiberationSans-Regular.ttf";
const FAMILY: &CStr = c"Liberation Sans";

/// The most images taken from one render (heavy typesetting gives thousands).
const MAX_IMAGES: usize = 16_384;

#[repr(C)]
struct TernAss {
    _private: [u8; 0],
}

#[repr(C)]
struct AssTrack {
    _private: [u8; 0],
}

#[repr(C)]
struct AssImageRaw {
    _private: [u8; 0],
}

/// csrc/assshim.c's `TernAssImage`.
#[repr(C)]
#[derive(Clone, Copy)]
struct RawImage {
    w: i32,
    h: i32,
    stride: i32,
    x: i32,
    y: i32,
    color: u32,
    bitmap: *const u8,
}

unsafe extern "C" {
    fn tern_ass_image_size() -> usize;
    fn tern_ass_new(font: *const c_char, family: *const c_char) -> *mut TernAss;
    fn tern_ass_free(t: *mut TernAss);
    fn tern_ass_set_fonts(
        t: *mut TernAss,
        n: c_int,
        names: *const *const c_char,
        data: *const *const c_char,
        sizes: *const c_int,
    ) -> c_int;
    fn tern_ass_track(t: *mut TernAss, header: *const c_char, size: c_int) -> *mut AssTrack;
    fn tern_ass_free_track(tr: *mut AssTrack);
    fn tern_ass_event(
        tr: *mut AssTrack,
        data: *const c_char,
        size: c_int,
        start_ms: i64,
        duration_ms: i64,
    );
    fn tern_ass_prune(tr: *mut AssTrack, before_ms: i64);
    fn tern_ass_flush(tr: *mut AssTrack);
    #[allow(clippy::too_many_arguments)]
    fn tern_ass_layout(
        t: *mut TernAss,
        w: c_int,
        h: c_int,
        top: c_int,
        bottom: c_int,
        left: c_int,
        right: c_int,
        storage_w: c_int,
        storage_h: c_int,
        par: f64,
        use_margins: c_int,
    );
    fn tern_ass_render(
        t: *mut TernAss,
        tr: *mut AssTrack,
        now_ms: i64,
        changed: *mut c_int,
    ) -> *const AssImageRaw;
    fn tern_ass_image(img: *const AssImageRaw, out: *mut RawImage, next: *mut *const AssImageRaw);
}

/// A libass library and renderer: one per player.
pub struct Engine {
    raw: *mut TernAss,
    /// The fonts the renderer holds besides the default (a file's attachments).
    fonts: Vec<Arc<[u8]>>,
}

// SAFETY: the library and renderer belong to this value alone and are used through `&mut
// self` (one thread at a time); libass keeps no thread-local state.
unsafe impl Send for Engine {}

impl Engine {
    /// The library and renderer with the default font; `None` (logged) when libass can't.
    pub fn new() -> Option<Engine> {
        // SAFETY: the shim's layout of the image struct, compared with this side's
        if unsafe { tern_ass_image_size() } != std::mem::size_of::<RawImage>() {
            log!("libass: the shim's image layout differs from the binding's; no text renderer");
            return None;
        }
        if !std::path::Path::new(FONT.to_str().unwrap_or_default()).is_file() {
            log!("libass: no {FONT:?}: text shows only in a file's own fonts");
        }
        // SAFETY: both strings are 'static and NUL-terminated (the shim keeps the pointers).
        let raw = unsafe { tern_ass_new(FONT.as_ptr(), FAMILY.as_ptr()) };
        if raw.is_null() {
            log!("libass: no library or renderer; no text renderer");
            return None;
        }
        Some(Engine {
            raw,
            fonts: Vec::new(),
        })
    }

    /// The fonts a file brings (none: back to the default font alone). False when the
    /// renderer couldn't be made again (no text then).
    fn set_fonts(&mut self, fonts: &[FontFile]) -> bool {
        let same = self.fonts.len() == fonts.len()
            && self
                .fonts
                .iter()
                .zip(fonts)
                .all(|(a, b)| Arc::ptr_eq(a, &b.data));
        if same {
            return true;
        }
        let names: Vec<CString> = fonts
            .iter()
            .map(|f| CString::new(f.name.replace('\0', "")).unwrap_or_default())
            .collect();
        let name_ptrs: Vec<*const c_char> = names.iter().map(|n| n.as_ptr()).collect();
        let data_ptrs: Vec<*const c_char> = fonts
            .iter()
            .map(|f| f.data.as_ptr().cast::<c_char>())
            .collect();
        let sizes: Vec<c_int> = fonts
            .iter()
            .map(|f| c_int::try_from(f.data.len()).unwrap_or(0))
            .collect();
        // SAFETY: the engine has no track alive (the caller freed it); the three arrays are
        // `fonts.len()` long and live through the call (libass copies the data and names).
        let r = unsafe {
            tern_ass_set_fonts(
                self.raw,
                fonts.len() as c_int,
                name_ptrs.as_ptr(),
                data_ptrs.as_ptr(),
                sizes.as_ptr(),
            )
        };
        self.fonts = fonts.iter().map(|f| f.data.clone()).collect();
        r == 0
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: made by tern_ass_new, freed once; no track of it is alive (AssText frees
        // its track before it gives the engine back).
        unsafe { tern_ass_free(self.raw) };
    }
}

/// The player's engine while no file has it.
pub type EngineSlot = Arc<Mutex<Option<Engine>>>;

/// The text renderer of one file, with the player's engine lent from `slot` (made at the
/// first file; given back when the file ends).
pub struct AssText {
    engine: Option<Engine>,
    slot: EngineSlot,
    track: *mut AssTrack,
    styled: bool,
    layout: Option<TextLayout>,
    said_large: bool,
}

// SAFETY: the track belongs to this value alone, used through `&mut self`; see Engine.
unsafe impl Send for AssText {}

impl AssText {
    /// The renderer for a file; `None` when libass can't be set up.
    pub fn new(slot: EngineSlot) -> Option<AssText> {
        let lent = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
        let engine = lent.or_else(Engine::new)?;
        Some(AssText {
            engine: Some(engine),
            slot,
            track: ptr::null_mut(),
            styled: false,
            layout: None,
            said_large: false,
        })
    }

    fn free_track(&mut self) {
        if !self.track.is_null() {
            // SAFETY: made by tern_ass_track, freed once.
            unsafe { tern_ass_free_track(self.track) };
            self.track = ptr::null_mut();
        }
    }

    fn apply_layout(&mut self) {
        let (Some(e), Some(l)) = (self.engine.as_ref(), self.layout) else {
            return;
        };
        let (top, bottom, left, right) = l.margins();
        let (sw, sh) = (l.storage.0.max(1), l.storage.1.max(1));
        // the pixel aspect: the picture's shape on the screen against its pixels'
        let par = if l.video.w > 0 && l.video.h > 0 {
            (f64::from(l.video.w) / f64::from(l.video.h)) / (f64::from(sw) / f64::from(sh))
        } else {
            1.0
        };
        let int = |v: u32| c_int::try_from(v).unwrap_or(c_int::MAX);
        // SAFETY: the engine is alive; plain values.
        unsafe {
            tern_ass_layout(
                e.raw,
                int(l.screen.0),
                int(l.screen.1),
                top,
                bottom,
                left,
                right,
                int(sw),
                int(sh),
                par,
                // plain text may sit in the bars; ASS keeps to the picture as authored
                c_int::from(!self.styled),
            )
        };
    }
}

impl Drop for AssText {
    fn drop(&mut self) {
        self.free_track();
        if let Some(mut e) = self.engine.take() {
            // the file's fonts go with it (up to 48 MB, and libass's copy)
            if e.set_fonts(&[]) {
                *self.slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(e);
            }
        }
    }
}

impl TextRenderer for AssText {
    fn track(&mut self, header: &str, styled: bool, fonts: &[FontFile]) {
        self.free_track();
        self.styled = styled;
        let Some(e) = self.engine.as_mut() else {
            return;
        };
        if !e.set_fonts(fonts) {
            log!("libass: the renderer can't be made again; text subtitles off");
            self.engine = None;
            return;
        }
        let size = c_int::try_from(header.len()).unwrap_or(0);
        // SAFETY: the engine is alive; the header is `size` bytes (not NUL-terminated: libass
        // takes the size), parsed during the call.
        self.track = unsafe { tern_ass_track(e.raw, header.as_ptr().cast::<c_char>(), size) };
        if self.track.is_null() {
            log!("libass: no track; text subtitles off for this stream");
        }
        // a new renderer, or a new margin rule
        self.apply_layout();
    }

    fn add(&mut self, ev: &TextEvent) {
        if self.track.is_null() {
            return;
        }
        let start = ev.start_us.div_euclid(1000);
        let duration = (ev.end() - ev.start_us).div_euclid(1000).max(1);
        let size = c_int::try_from(ev.ass.len()).unwrap_or(0);
        // SAFETY: the track is alive; the event's text is `size` bytes, parsed and copied
        // during the call.
        unsafe {
            tern_ass_event(
                self.track,
                ev.ass.as_ptr().cast::<c_char>(),
                size,
                start,
                duration,
            )
        };
    }

    fn forget(&mut self, before_us: Option<i64>) {
        if self.track.is_null() {
            return;
        }
        // SAFETY: the track is alive.
        unsafe {
            match before_us {
                Some(t) => tern_ass_prune(self.track, t.div_euclid(1000)),
                None => tern_ass_flush(self.track),
            }
        }
    }

    fn layout(&mut self, layout: &TextLayout) {
        self.layout = Some(*layout);
        self.apply_layout();
    }

    fn render(&mut self, at_us: i64, force: bool, map: &ColourMap) -> Rendered {
        let (Some(e), Some(layout)) = (self.engine.as_ref(), self.layout) else {
            return Rendered::Picture(None);
        };
        if self.track.is_null() {
            return Rendered::Picture(None);
        }
        let mut changed: c_int = 0;
        // SAFETY: engine and track alive; the images stay valid until the next render, and
        // are copied into a picture below, before this function returns.
        let mut img =
            unsafe { tern_ass_render(e.raw, self.track, at_us.div_euclid(1000), &mut changed) };
        if changed == 0 && !force {
            return Rendered::Same;
        }
        let mut images = Vec::new();
        while !img.is_null() && images.len() < MAX_IMAGES {
            let mut r = RawImage {
                w: 0,
                h: 0,
                stride: 0,
                x: 0,
                y: 0,
                color: 0,
                bitmap: ptr::null(),
            };
            let mut next = ptr::null();
            // SAFETY: `img` is an image of the list the render returned; the shim writes
            // `r` and `next` only.
            unsafe { tern_ass_image(img, &mut r, &mut next) };
            img = next;
            if r.bitmap.is_null() || r.w <= 0 || r.h <= 0 || r.stride < r.w {
                continue;
            }
            let len = (r.h as usize - 1) * r.stride as usize + r.w as usize;
            // SAFETY: libass guarantees `stride * (h - 1) + w` bytes at `bitmap` (ass.h,
            // ASS_Image), alive until the next render, which needs `&mut self`.
            let mask = unsafe { std::slice::from_raw_parts(r.bitmap, len) };
            images.push(AssImage {
                x: r.x,
                y: r.y,
                w: r.w as u32,
                h: r.h as u32,
                stride: r.stride as usize,
                mask,
                colour: r.color,
            });
        }
        let picture = blend_ass(&images, layout.screen, map);
        if picture.is_none()
            && !self.said_large
            && let Some(b) = ass_bounds(&images, layout.screen)
            && (b.w > MAX_PICTURE.0 || b.h > MAX_PICTURE.1)
        {
            self.said_large = true;
            log!(
                "text subtitles: a {}x{} picture is larger than {}x{}: not shown (said once)",
                b.w,
                b.h,
                MAX_PICTURE.0,
                MAX_PICTURE.1
            );
        }
        Rendered::Picture(picture)
    }
}
