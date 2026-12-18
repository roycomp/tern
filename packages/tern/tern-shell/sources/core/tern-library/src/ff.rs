// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's binding to FFmpeg (the Pi's build only, `cfg(tern_hw)`): TLS for HTTPS and
//! pictures decoded. Every FFmpeg struct is handled in csrc/ffpic.c (compiled against the
//! sysroot's headers); Rust holds only opaque pointers and the shim's own `TernPic`.
//!
//! - [`Tls`]: a [`Connector`] to TMDB's hosts through FFmpeg's `tls` protocol (OpenSSL):
//!   the certificate verified against `crate::tmdb::CA_FILE` (a parameter) and its name against the host,
//!   a timeout on each read and write, and the exchange's deadline checked by FFmpeg's
//!   interrupt callback. [`TlsStream`] closes its context on drop.
//! - [`Pictures`]: a [`Decoder`] of JPEG, PNG and WebP by FFmpeg's decoders (`mjpeg`, `png`,
//!   `webp`) and libswscale, to straight RGBA, at most [`MAX_SIDE`] each way.
//!
//! The crate's only other `unsafe` is `sqlite.rs`.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io;
use std::ptr;
use std::time::Instant;

use crate::pictures::{Decoder, Format, MAX_FILE, MAX_SIDE, Rgba};
use crate::tmdb::http::{Connector, HOSTS, NetError, Stream};

/// FFmpeg's `AVIOContext`, opaque.
#[repr(C)]
struct AvioContext {
    _private: [u8; 0],
}

/// The shim's `struct tern_pic`.
#[repr(C)]
struct TernPic {
    frame: *mut c_void,
    data: *const u8,
    linesize: c_int,
    width: c_int,
    height: c_int,
}

unsafe extern "C" {
    fn tern_net_init() -> c_int;
    fn tern_tls_open(
        host: *const c_char,
        port: c_int,
        ca_file: *const c_char,
        timeout_us: i64,
        interrupt: extern "C" fn(*mut c_void) -> c_int,
        opaque: *mut c_void,
        out: *mut *mut AvioContext,
        err: *mut c_char,
        errlen: c_int,
    ) -> c_int;
    fn tern_tls_write(io: *mut AvioContext, buf: *const u8, len: c_int) -> c_int;
    fn tern_tls_read(io: *mut AvioContext, buf: *mut u8, len: c_int) -> c_int;
    fn tern_tls_close(io: *mut *mut AvioContext);
    fn tern_tls_error(ret: c_int, err: *mut c_char, errlen: c_int);
    fn tern_pic_decode(
        bytes: *const u8,
        len: c_int,
        codec: *const c_char,
        max_w: c_int,
        max_h: c_int,
        max_side: c_int,
        out: *mut TernPic,
        err: *mut c_char,
        errlen: c_int,
    ) -> c_int;
    fn tern_pic_free(p: *mut TernPic);
}

/// FFmpeg's `AVERROR(ETIMEDOUT)` and `AVERROR_EXIT` (the interrupt callback said stop).
const AVERROR_ETIMEDOUT: c_int = -libc::ETIMEDOUT;
const AVERROR_EXIT: c_int = -0x5449_5845; // FFERRTAG('E','X','I','T')

fn text(buf: &[c_char]) -> String {
    // `c_char` is `u8` on aarch64 and `i8` elsewhere
    #[allow(clippy::unnecessary_cast)]
    let bytes: Vec<u8> = buf.iter().map(|&c| c as u8).collect();
    match CStr::from_bytes_until_nul(&bytes) {
        Ok(s) => s.to_string_lossy().into_owned(),
        Err(_) => String::from_utf8_lossy(&bytes).into_owned(),
    }
}

fn error_text(ret: c_int) -> String {
    let mut err: [c_char; 128] = [0; 128];
    // SAFETY: `err` is a writable buffer of the length passed; the shim writes at most that,
    // NUL-ended.
    unsafe { tern_tls_error(ret, err.as_mut_ptr(), err.len() as c_int) };
    text(&err)
}

/// The exchange's deadline, read by FFmpeg's interrupt callback.
struct Deadline(Instant);

extern "C" fn interrupted(opaque: *mut c_void) -> c_int {
    if opaque.is_null() {
        return 0;
    }
    // SAFETY: `opaque` is the `Box<Deadline>` of the `TlsStream` whose context calls this:
    // the box outlives the context (closed first on drop), and nothing writes it meanwhile.
    let deadline = unsafe { &*(opaque as *const Deadline) };
    c_int::from(Instant::now() >= deadline.0)
}

/// A TLS connection to one of TMDB's hosts.
pub struct TlsStream {
    io: *mut AvioContext,
    // read by `interrupted` through the context: dropped after it
    _deadline: Box<Deadline>,
}

impl Drop for TlsStream {
    fn drop(&mut self) {
        // SAFETY: `io` is the context `tern_tls_open` opened (or null); `tern_tls_close`
        // closes it and sets it to null, so it is closed once.
        unsafe { tern_tls_close(&mut self.io) };
    }
}

fn io_error(ret: c_int) -> io::Error {
    match ret {
        AVERROR_ETIMEDOUT | AVERROR_EXIT => io::Error::new(io::ErrorKind::TimedOut, "timed out"),
        _ => io::Error::other(error_text(ret)),
    }
}

impl io::Read for TlsStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let len = c_int::try_from(buf.len()).unwrap_or(c_int::MAX);
        // SAFETY: `io` is open (a `TlsStream` exists only with one); `buf` is writable for
        // `len` bytes, and the shim reads at most that many into it.
        let n = unsafe { tern_tls_read(self.io, buf.as_mut_ptr(), len) };
        if n < 0 {
            return Err(io_error(n));
        }
        Ok(usize::try_from(n).unwrap_or(0).min(buf.len()))
    }
}

impl io::Write for TlsStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let len = c_int::try_from(buf.len()).unwrap_or(c_int::MAX);
        // SAFETY: `io` is open; `buf` is readable for `len` bytes, which the shim writes
        // through and flushes before it returns.
        let ret = unsafe { tern_tls_write(self.io, buf.as_ptr(), len) };
        if ret < 0 {
            return Err(io_error(ret));
        }
        Ok(usize::try_from(len).unwrap_or(0))
    }

    fn flush(&mut self) -> io::Result<()> {
        // every write is flushed by the shim
        Ok(())
    }
}

/// TLS through FFmpeg: to [`HOSTS`] only as a [`Connector`]; to another host only through
/// [`Tls::open`], which the requests to the user's Radarr or Sonarr use.
pub struct Tls {
    ca_file: CString,
}

impl Tls {
    /// TLS checked against the CA bundle `ca_file` (normally `crate::tmdb::CA_FILE`).
    pub fn new(ca_file: &str) -> Result<Tls, NetError> {
        // SAFETY: no arguments; FFmpeg's network init is safe to call more than once.
        unsafe { tern_net_init() };
        Ok(Tls {
            ca_file: CString::new(ca_file).map_err(|_| NetError::Connect("CA file path".into()))?,
        })
    }
}

impl Connector for Tls {
    fn connect(&mut self, host: &str, deadline: Instant) -> Result<Box<dyn Stream>, NetError> {
        if !HOSTS.contains(&host) {
            return Err(NetError::Refused);
        }
        self.open(host, 443, deadline)
    }
}

impl Tls {
    /// A TLS connection to `host` (a name or an address; an IPv6 one without brackets) on
    /// `port`, its certificate checked as [`Tls`] says. TMDB's hosts on 443 through
    /// [`Connector`]; the user's Radarr or Sonarr (`crate::arr::http`) on the port its URL
    /// names.
    pub fn open(
        &mut self,
        host: &str,
        port: u16,
        deadline: Instant,
    ) -> Result<Box<dyn Stream>, NetError> {
        if host.is_empty() || port == 0 {
            return Err(NetError::Refused);
        }
        let host_c = CString::new(host).map_err(|_| NetError::Refused)?;
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(NetError::Timeout);
        }
        let timeout_us = i64::try_from(left.as_micros()).unwrap_or(i64::MAX);
        let mut deadline = Box::new(Deadline(deadline));
        let mut io: *mut AvioContext = ptr::null_mut();
        let mut err: [c_char; 160] = [0; 160];
        let opaque: *mut Deadline = &mut *deadline;
        // SAFETY: `host_c` and `ca_file` are NUL-ended and live through the call (FFmpeg
        // copies the options; the shim checks `port`'s range); `interrupted` reads `opaque`, a `Deadline` boxed in the
        // `TlsStream` that owns the context it is given to (or dropped here after the
        // context failed to open); `io` and `err` are writable, `err` of the length passed.
        let ret = unsafe {
            tern_tls_open(
                host_c.as_ptr(),
                c_int::from(port),
                self.ca_file.as_ptr(),
                timeout_us,
                interrupted,
                opaque.cast(),
                &mut io,
                err.as_mut_ptr(),
                err.len() as c_int,
            )
        };
        if ret < 0 || io.is_null() {
            return Err(match ret {
                AVERROR_ETIMEDOUT | AVERROR_EXIT => NetError::Timeout,
                _ => NetError::Connect(text(&err)),
            });
        }
        Ok(Box::new(TlsStream {
            io,
            _deadline: deadline,
        }))
    }
}

/// Pictures decoded through FFmpeg.
pub struct Pictures;

/// A decoded picture held by FFmpeg until dropped.
struct Decoded(TernPic);

impl Drop for Decoded {
    fn drop(&mut self) {
        // SAFETY: the frame `tern_pic_decode` gave (or null); `tern_pic_free` frees it once
        // and sets it to null.
        unsafe { tern_pic_free(&mut self.0) };
    }
}

impl Decoder for Pictures {
    fn decode(
        &mut self,
        bytes: &[u8],
        format: Format,
        max_w: u32,
        max_h: u32,
    ) -> Result<Rgba, String> {
        if bytes.is_empty() || bytes.len() > MAX_FILE {
            return Err("not a picture's size".into());
        }
        let codec: &CStr = match format {
            Format::Jpeg => c"mjpeg",
            Format::Png => c"png",
            Format::Webp => c"webp",
        };
        let clamp = |v: u32| c_int::try_from(v.min(MAX_SIDE)).unwrap_or(0);
        let mut out = Decoded(TernPic {
            frame: ptr::null_mut(),
            data: ptr::null(),
            linesize: 0,
            width: 0,
            height: 0,
        });
        let mut err: [c_char; 160] = [0; 160];
        let len = c_int::try_from(bytes.len()).map_err(|_| "too large".to_string())?;
        // SAFETY: `bytes` is readable for `len` bytes (the shim copies them into a packet of
        // its own); `codec` is NUL-ended; `out.0` and `err` are writable, `err` of the length
        // passed; on success `out.0` holds a frame `Decoded` frees.
        let ret = unsafe {
            tern_pic_decode(
                bytes.as_ptr(),
                len,
                codec.as_ptr(),
                clamp(max_w),
                clamp(max_h),
                MAX_SIDE as c_int,
                &mut out.0,
                err.as_mut_ptr(),
                err.len() as c_int,
            )
        };
        if ret < 0 {
            return Err(text(&err));
        }
        let p = &out.0;
        let (Ok(w), Ok(h), Ok(stride)) = (
            usize::try_from(p.width),
            usize::try_from(p.height),
            usize::try_from(p.linesize),
        ) else {
            return Err("the decoder gave no size".into());
        };
        if p.data.is_null() || w == 0 || h == 0 || stride < w * 4 {
            return Err("the decoder gave no picture".into());
        }
        let mut pixels = Vec::with_capacity(w * h * 4);
        for row in 0..h {
            // SAFETY: the frame's first plane holds `h` rows of `stride` bytes, of which the
            // first `w * 4` are the row's RGBA (checked above); it lives until `out` drops.
            let line = unsafe { std::slice::from_raw_parts(p.data.add(row * stride), w * 4) };
            pixels.extend_from_slice(line);
        }
        Ok(Rgba {
            width: w as u32,
            height: h as u32,
            pixels,
        })
    }
}
