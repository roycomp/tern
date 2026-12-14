// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Binding module: alsa-lib's PCM and control API, for the Pi only (`cfg(tern_hw)`). Every
//! ALSA type is opaque (allocated by its `_malloc` function); the enum values used here are
//! checked against the sysroot's headers by `_Static_assert`s in csrc/ffshim.c.

use std::ffi::{CStr, CString, c_char, c_int, c_long, c_uint, c_void};
use std::fmt;
use std::ptr;
use std::time::Duration;

#[repr(C)]
struct SndPcm {
    _o: [u8; 0],
}
#[repr(C)]
struct HwParams {
    _o: [u8; 0],
}
#[repr(C)]
struct SwParams {
    _o: [u8; 0],
}
#[repr(C)]
struct Status {
    _o: [u8; 0],
}
#[repr(C)]
struct SndCtl {
    _o: [u8; 0],
}
#[repr(C)]
struct ElemId {
    _o: [u8; 0],
}
#[repr(C)]
struct ElemInfo {
    _o: [u8; 0],
}
#[repr(C)]
struct ElemValue {
    _o: [u8; 0],
}

/// `snd_pcm_chmap_t`: a count, then that many positions.
#[repr(C)]
struct Chmap {
    channels: c_uint,
    pos: [c_uint; 0],
}

#[repr(C)]
#[derive(Default)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

type Uframes = std::ffi::c_ulong;
type Sframes = c_long;

const STREAM_PLAYBACK: c_int = 0;
const ACCESS_RW_INTERLEAVED: c_int = 3;
const FORMAT_S16_LE: c_int = 2;
const FORMAT_S32_LE: c_int = 10;
const PCM_NONBLOCK: c_int = 1;
const TSTAMP_ENABLE: c_int = 1;
const TSTAMP_TYPE_MONOTONIC: c_int = 1;
const CTL_ELEM_IFACE_PCM: c_int = 3;
const STATE_PREPARED: c_int = 2;
const STATE_RUNNING: c_int = 3;
const STATE_XRUN: c_int = 4;
const STATE_PAUSED: c_int = 6;
const STATE_SUSPENDED: c_int = 7;
const STATE_DISCONNECTED: c_int = 8;

unsafe extern "C" {
    fn snd_strerror(err: c_int) -> *const c_char;
    fn snd_pcm_open(
        pcm: *mut *mut SndPcm,
        name: *const c_char,
        stream: c_int,
        mode: c_int,
    ) -> c_int;
    fn snd_pcm_close(pcm: *mut SndPcm) -> c_int;
    fn snd_pcm_get_chmap(pcm: *mut SndPcm) -> *mut Chmap;
    fn snd_pcm_hw_params_malloc(p: *mut *mut HwParams) -> c_int;
    fn snd_pcm_hw_params_free(p: *mut HwParams);
    fn snd_pcm_hw_params_any(pcm: *mut SndPcm, p: *mut HwParams) -> c_int;
    fn snd_pcm_hw_params_set_access(pcm: *mut SndPcm, p: *mut HwParams, access: c_int) -> c_int;
    fn snd_pcm_hw_params_set_format(pcm: *mut SndPcm, p: *mut HwParams, format: c_int) -> c_int;
    fn snd_pcm_hw_params_set_channels(pcm: *mut SndPcm, p: *mut HwParams, val: c_uint) -> c_int;
    fn snd_pcm_hw_params_set_rate_resample(
        pcm: *mut SndPcm,
        p: *mut HwParams,
        val: c_uint,
    ) -> c_int;
    fn snd_pcm_hw_params_set_rate(
        pcm: *mut SndPcm,
        p: *mut HwParams,
        val: c_uint,
        dir: c_int,
    ) -> c_int;
    fn snd_pcm_hw_params_set_buffer_time_near(
        pcm: *mut SndPcm,
        p: *mut HwParams,
        val: *mut c_uint,
        dir: *mut c_int,
    ) -> c_int;
    fn snd_pcm_hw_params_set_period_time_near(
        pcm: *mut SndPcm,
        p: *mut HwParams,
        val: *mut c_uint,
        dir: *mut c_int,
    ) -> c_int;
    fn snd_pcm_hw_params(pcm: *mut SndPcm, p: *mut HwParams) -> c_int;
    fn snd_pcm_hw_params_get_buffer_size(p: *const HwParams, val: *mut Uframes) -> c_int;
    fn snd_pcm_hw_params_get_period_size(
        p: *const HwParams,
        val: *mut Uframes,
        dir: *mut c_int,
    ) -> c_int;
    fn snd_pcm_hw_params_can_pause(p: *const HwParams) -> c_int;
    fn snd_pcm_hw_params_is_batch(p: *const HwParams) -> c_int;
    fn snd_pcm_sw_params_malloc(p: *mut *mut SwParams) -> c_int;
    fn snd_pcm_sw_params_free(p: *mut SwParams);
    fn snd_pcm_sw_params_current(pcm: *mut SndPcm, p: *mut SwParams) -> c_int;
    fn snd_pcm_sw_params_set_tstamp_mode(pcm: *mut SndPcm, p: *mut SwParams, val: c_int) -> c_int;
    fn snd_pcm_sw_params_set_tstamp_type(pcm: *mut SndPcm, p: *mut SwParams, val: c_int) -> c_int;
    fn snd_pcm_sw_params_get_boundary(p: *const SwParams, val: *mut Uframes) -> c_int;
    fn snd_pcm_sw_params_set_start_threshold(
        pcm: *mut SndPcm,
        p: *mut SwParams,
        val: Uframes,
    ) -> c_int;
    fn snd_pcm_sw_params_set_avail_min(pcm: *mut SndPcm, p: *mut SwParams, val: Uframes) -> c_int;
    fn snd_pcm_sw_params_set_silence_threshold(
        pcm: *mut SndPcm,
        p: *mut SwParams,
        val: Uframes,
    ) -> c_int;
    fn snd_pcm_sw_params_set_silence_size(
        pcm: *mut SndPcm,
        p: *mut SwParams,
        val: Uframes,
    ) -> c_int;
    fn snd_pcm_sw_params(pcm: *mut SndPcm, p: *mut SwParams) -> c_int;
    fn snd_pcm_writei(pcm: *mut SndPcm, buf: *const c_void, frames: Uframes) -> Sframes;
    fn snd_pcm_start(pcm: *mut SndPcm) -> c_int;
    fn snd_pcm_drop(pcm: *mut SndPcm) -> c_int;
    fn snd_pcm_prepare(pcm: *mut SndPcm) -> c_int;
    fn snd_pcm_pause(pcm: *mut SndPcm, enable: c_int) -> c_int;
    fn snd_pcm_avail(pcm: *mut SndPcm) -> Sframes;
    fn snd_pcm_rewindable(pcm: *mut SndPcm) -> Sframes;
    fn snd_pcm_rewind(pcm: *mut SndPcm, frames: Uframes) -> Sframes;
    fn snd_pcm_recover(pcm: *mut SndPcm, err: c_int, silent: c_int) -> c_int;
    fn snd_pcm_wait(pcm: *mut SndPcm, timeout: c_int) -> c_int;
    fn snd_pcm_status_malloc(p: *mut *mut Status) -> c_int;
    fn snd_pcm_status_free(p: *mut Status);
    fn snd_pcm_status(pcm: *mut SndPcm, p: *mut Status) -> c_int;
    fn snd_pcm_status_get_state(p: *const Status) -> c_int;
    fn snd_pcm_status_get_delay(p: *const Status) -> Sframes;
    fn snd_pcm_status_get_avail(p: *const Status) -> Uframes;
    fn snd_pcm_status_get_htstamp(p: *const Status, t: *mut Timespec);
    fn snd_ctl_open(ctl: *mut *mut SndCtl, name: *const c_char, mode: c_int) -> c_int;
    fn snd_ctl_close(ctl: *mut SndCtl) -> c_int;
    fn snd_ctl_elem_id_malloc(p: *mut *mut ElemId) -> c_int;
    fn snd_ctl_elem_id_free(p: *mut ElemId);
    fn snd_ctl_elem_id_set_interface(p: *mut ElemId, iface: c_int);
    fn snd_ctl_elem_id_set_name(p: *mut ElemId, name: *const c_char);
    fn snd_ctl_elem_id_set_device(p: *mut ElemId, dev: c_uint);
    fn snd_ctl_elem_info_malloc(p: *mut *mut ElemInfo) -> c_int;
    fn snd_ctl_elem_info_free(p: *mut ElemInfo);
    fn snd_ctl_elem_info_set_id(p: *mut ElemInfo, id: *const ElemId);
    fn snd_ctl_elem_info(ctl: *mut SndCtl, p: *mut ElemInfo) -> c_int;
    fn snd_ctl_elem_info_get_count(p: *const ElemInfo) -> c_uint;
    fn snd_ctl_elem_value_malloc(p: *mut *mut ElemValue) -> c_int;
    fn snd_ctl_elem_value_free(p: *mut ElemValue);
    fn snd_ctl_elem_value_set_id(p: *mut ElemValue, id: *const ElemId);
    fn snd_ctl_elem_read(ctl: *mut SndCtl, p: *mut ElemValue) -> c_int;
    fn snd_ctl_elem_value_get_bytes(p: *const ElemValue) -> *const c_void;
}

/// An ALSA error: what was tried and alsa-lib's code (a negative errno) and text.
#[derive(Debug, Clone)]
pub struct AlsaError {
    pub what: &'static str,
    pub code: i32,
}

impl fmt::Display for AlsaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // SAFETY: snd_strerror returns a static NUL-terminated string.
        let text = unsafe { CStr::from_ptr(snd_strerror(self.code)) }.to_string_lossy();
        write!(f, "{}: {} ({})", self.what, text, self.code)
    }
}

impl std::error::Error for AlsaError {}

fn check(what: &'static str, code: c_int) -> Result<c_int, AlsaError> {
    if code < 0 {
        Err(AlsaError { what, code })
    } else {
        Ok(code)
    }
}

/// The PCM's state, as far as playback cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PcmState {
    Prepared,
    Running,
    Xrun,
    Paused,
    Suspended,
    Disconnected,
    Other(i32),
}

/// One `snd_pcm_status` reading: the delay and the time it was true at, taken together.
#[derive(Clone, Copy, Debug)]
pub struct PcmStatus {
    pub state: PcmState,
    pub delay_frames: i64,
    pub avail_frames: u64,
    /// `CLOCK_MONOTONIC` in microseconds; 0 when the driver gave none.
    pub tstamp_us: i64,
}

/// The samples written: S16_LE for IEC 61937 bursts, S32_LE for decoded audio (the iec958
/// plugin keeps its top 24 bits in each subframe).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    S16,
    S32,
}

impl Format {
    pub fn bytes(self) -> usize {
        match self {
            Format::S16 => 2,
            Format::S32 => 4,
        }
    }

    /// The significant bits of a sample.
    pub fn bits(self) -> u32 {
        match self {
            Format::S16 => 16,
            Format::S32 => 32,
        }
    }

    fn alsa(self) -> c_int {
        match self {
            Format::S16 => FORMAT_S16_LE,
            Format::S32 => FORMAT_S32_LE,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Format::S16 => "S16_LE",
            Format::S32 => "S32_LE",
        }
    }
}

/// What `open` set, for the log and the status.
#[derive(Clone, Debug)]
pub struct PcmConfig {
    pub device: String,
    pub rate: u32,
    pub channels: u32,
    pub format: Format,
    pub buffer_frames: u64,
    pub period_frames: u64,
    pub boundary: u64,
    pub can_pause: bool,
    /// The hardware's position moves in whole periods (`SNDRV_PCM_INFO_BATCH`): what was
    /// written past it may already be fetched.
    pub batch: bool,
}

/// An open playback PCM, non-blocking, interleaved, started by hand.
pub struct Pcm {
    pcm: *mut SndPcm,
    status: *mut Status,
    pub config: PcmConfig,
}

// SAFETY: a PCM handle is used by one thread at a time (`&mut self` everywhere); alsa-lib
// keeps no thread-local state for it.
unsafe impl Send for Pcm {}

/// Frees an ALSA parameter block on drop.
struct Block<T> {
    ptr: *mut T,
    free: unsafe extern "C" fn(*mut T),
}

impl<T> Drop for Block<T> {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: allocated by the matching `_malloc`, freed once.
            unsafe { (self.free)(self.ptr) };
        }
    }
}

fn block<T>(
    what: &'static str,
    malloc: unsafe extern "C" fn(*mut *mut T) -> c_int,
    free: unsafe extern "C" fn(*mut T),
) -> Result<Block<T>, AlsaError> {
    let mut ptr = ptr::null_mut();
    // SAFETY: `_malloc` fills the pointer or fails.
    check(what, unsafe { malloc(&mut ptr) })?;
    Ok(Block { ptr, free })
}

impl Pcm {
    /// Opens `device` for `channels` × `format` at exactly `rate`, with a buffer of about
    /// `buffer` in `periods` periods, monotonic timestamps, start by hand (`start_threshold` =
    /// boundary) and silence after an underrun (`silence_size` = boundary).
    pub fn open(
        device: &str,
        rate: u32,
        channels: u32,
        format: Format,
        buffer: Duration,
        periods: u32,
    ) -> Result<Pcm, AlsaError> {
        let name = CString::new(device).map_err(|_| AlsaError {
            what: "device name",
            code: -22,
        })?;
        let mut pcm = ptr::null_mut();
        // SAFETY: `pcm` is filled on success; the name is NUL-terminated.
        check("snd_pcm_open", unsafe {
            snd_pcm_open(&mut pcm, name.as_ptr(), STREAM_PLAYBACK, PCM_NONBLOCK)
        })?;
        let mut status = ptr::null_mut();
        // SAFETY: as above.
        if let Err(e) = check("snd_pcm_status_malloc", unsafe {
            snd_pcm_status_malloc(&mut status)
        }) {
            // SAFETY: opened above, closed once.
            unsafe { snd_pcm_close(pcm) };
            return Err(e);
        }
        let mut p = Pcm {
            pcm,
            status,
            config: PcmConfig {
                device: device.to_string(),
                rate,
                channels,
                format,
                buffer_frames: 0,
                period_frames: 0,
                boundary: 0,
                can_pause: false,
                batch: false,
            },
        };
        p.hw_params(rate, channels, buffer, periods)?;
        p.sw_params()?;
        Ok(p)
    }

    fn hw_params(
        &mut self,
        rate: u32,
        channels: u32,
        buffer: Duration,
        periods: u32,
    ) -> Result<(), AlsaError> {
        let hw = block(
            "snd_pcm_hw_params_malloc",
            snd_pcm_hw_params_malloc,
            snd_pcm_hw_params_free,
        )?;
        let (pcm, h) = (self.pcm, hw.ptr);
        let mut buffer_us = buffer.as_micros().clamp(10_000, 2_000_000) as c_uint;
        let mut period_us = buffer_us / periods.clamp(2, 16);
        let mut dir = 0;
        // SAFETY: each call takes the open PCM and the allocated block, plus plain values or
        // pointers to locals it may write.
        unsafe {
            check("hw_params_any", snd_pcm_hw_params_any(pcm, h))?;
            check(
                "hw_params access RW_INTERLEAVED",
                snd_pcm_hw_params_set_access(pcm, h, ACCESS_RW_INTERLEAVED),
            )?;
            check(
                match self.config.format {
                    Format::S16 => "hw_params format S16_LE",
                    Format::S32 => "hw_params format S32_LE",
                },
                snd_pcm_hw_params_set_format(pcm, h, self.config.format.alsa()),
            )?;
            check(
                "hw_params channels",
                snd_pcm_hw_params_set_channels(pcm, h, channels),
            )?;
            check(
                "hw_params rate_resample 0",
                snd_pcm_hw_params_set_rate_resample(pcm, h, 0),
            )?;
            check(
                "hw_params rate (exact)",
                snd_pcm_hw_params_set_rate(pcm, h, rate, 0),
            )?;
            check(
                "hw_params buffer_time",
                snd_pcm_hw_params_set_buffer_time_near(pcm, h, &mut buffer_us, &mut dir),
            )?;
            check(
                "hw_params period_time",
                snd_pcm_hw_params_set_period_time_near(pcm, h, &mut period_us, &mut dir),
            )?;
            check("snd_pcm_hw_params", snd_pcm_hw_params(pcm, h))?;
            let (mut bs, mut ps) = (0, 0);
            check(
                "get_buffer_size",
                snd_pcm_hw_params_get_buffer_size(h, &mut bs),
            )?;
            check(
                "get_period_size",
                snd_pcm_hw_params_get_period_size(h, &mut ps, &mut dir),
            )?;
            self.config.buffer_frames = bs;
            self.config.period_frames = ps;
            self.config.can_pause = snd_pcm_hw_params_can_pause(h) == 1;
            self.config.batch = snd_pcm_hw_params_is_batch(h) == 1;
        }
        Ok(())
    }

    fn sw_params(&mut self) -> Result<(), AlsaError> {
        let sw = block(
            "snd_pcm_sw_params_malloc",
            snd_pcm_sw_params_malloc,
            snd_pcm_sw_params_free,
        )?;
        let (pcm, s) = (self.pcm, sw.ptr);
        // SAFETY: as in hw_params.
        unsafe {
            check("sw_params_current", snd_pcm_sw_params_current(pcm, s))?;
            let mut boundary = 0;
            check(
                "get_boundary",
                snd_pcm_sw_params_get_boundary(s, &mut boundary),
            )?;
            check(
                "tstamp_mode ENABLE",
                snd_pcm_sw_params_set_tstamp_mode(pcm, s, TSTAMP_ENABLE),
            )?;
            check(
                "tstamp_type MONOTONIC",
                snd_pcm_sw_params_set_tstamp_type(pcm, s, TSTAMP_TYPE_MONOTONIC),
            )?;
            check(
                "start_threshold",
                snd_pcm_sw_params_set_start_threshold(pcm, s, boundary),
            )?;
            check(
                "avail_min",
                snd_pcm_sw_params_set_avail_min(pcm, s, self.config.period_frames as Uframes),
            )?;
            check(
                "silence_threshold",
                snd_pcm_sw_params_set_silence_threshold(pcm, s, 0),
            )?;
            check(
                "silence_size",
                snd_pcm_sw_params_set_silence_size(pcm, s, boundary),
            )?;
            check("snd_pcm_sw_params", snd_pcm_sw_params(pcm, s))?;
            self.config.boundary = boundary;
        }
        Ok(())
    }

    fn frame_bytes(&self) -> usize {
        self.config.channels as usize * self.config.format.bytes()
    }

    /// The channel map the driver reports now (after `hw_params`): one `SND_CHMAP_*` position
    /// per channel; `None` when it reports none.
    pub fn chmap(&mut self) -> Option<Vec<u32>> {
        // SAFETY: a plain call on the open PCM; it returns a malloc'ed map or null.
        let map = unsafe { snd_pcm_get_chmap(self.pcm) };
        if map.is_null() {
            return None;
        }
        // SAFETY: alsa-lib's map holds `channels` positions after the count (a flexible
        // array); it is read, copied, then freed once with free(), as alsa-lib documents.
        unsafe {
            let n = ((*map).channels as usize).min(64);
            let pos = std::ptr::addr_of!((*map).pos).cast::<c_uint>();
            let v = std::slice::from_raw_parts(pos, n).to_vec();
            libc::free(map.cast());
            Some(v)
        }
    }

    /// Writes whole frames from `bytes` without blocking; returns the frames taken (0 when
    /// the buffer is full). An underrun or suspend comes back as an error for `recover`.
    pub fn write(&mut self, bytes: &[u8]) -> Result<usize, AlsaError> {
        let frames = bytes.len() / self.frame_bytes();
        if frames == 0 {
            return Ok(0);
        }
        // SAFETY: `bytes` holds at least `frames` whole frames; alsa-lib only reads them.
        let r = unsafe { snd_pcm_writei(self.pcm, bytes.as_ptr().cast(), frames as Uframes) };
        if r == -(libc::EAGAIN as Sframes) {
            Ok(0)
        } else if r < 0 {
            Err(AlsaError {
                what: "snd_pcm_writei",
                code: r as i32,
            })
        } else {
            Ok(r as usize)
        }
    }

    pub fn start(&mut self) -> Result<(), AlsaError> {
        // SAFETY: a plain call on the open PCM.
        check("snd_pcm_start", unsafe { snd_pcm_start(self.pcm) }).map(|_| ())
    }

    /// Stops at once, dropping what is buffered, and prepares for new data.
    pub fn drop_and_prepare(&mut self) -> Result<(), AlsaError> {
        // SAFETY: plain calls on the open PCM.
        unsafe {
            snd_pcm_drop(self.pcm);
            check("snd_pcm_prepare", snd_pcm_prepare(self.pcm)).map(|_| ())
        }
    }

    pub fn pause(&mut self, on: bool) -> Result<(), AlsaError> {
        // SAFETY: a plain call on the open PCM.
        check("snd_pcm_pause", unsafe {
            snd_pcm_pause(self.pcm, c_int::from(on))
        })
        .map(|_| ())
    }

    /// Frames the PCM has room for now (`snd_pcm_avail`: the hardware's position read).
    pub fn avail(&mut self) -> Result<u64, AlsaError> {
        // SAFETY: a plain call on the open PCM.
        let r = unsafe { snd_pcm_avail(self.pcm) };
        if r < 0 {
            Err(AlsaError {
                what: "snd_pcm_avail",
                code: r as i32,
            })
        } else {
            Ok(r as u64)
        }
    }

    /// Frames written but not yet played that [`Pcm::rewind`] may take back now, with the
    /// hardware's position read first (`snd_pcm_avail` syncs it through the iec958 plugin,
    /// whose own count would otherwise be as old as the last write).
    pub fn rewindable(&mut self) -> Result<u64, AlsaError> {
        // SAFETY: a plain call on the open PCM.
        let r = unsafe { snd_pcm_avail(self.pcm) };
        if r < 0 {
            return Err(AlsaError {
                what: "snd_pcm_avail",
                code: r as i32,
            });
        }
        // SAFETY: a plain call on the open PCM.
        let r = unsafe { snd_pcm_rewindable(self.pcm) };
        if r < 0 {
            Err(AlsaError {
                what: "snd_pcm_rewindable",
                code: r as i32,
            })
        } else {
            Ok(r as u64)
        }
    }

    /// Takes back up to `frames` of the last written, unplayed frames: the next write goes
    /// where they were. The frames taken back. On the `hdmi:` device the iec958 plugin moves
    /// its channel-status counter back by the frames taken (alsa-lib's
    /// `snd_pcm_iec958_rewind`), which on HBR is a quarter of what writing them moved it: the
    /// sink rewinds there in multiples of 64 frames (`WireFormat::rewind_align`). Its forward
    /// rewinds too, which is why there is no `forward` here.
    pub fn rewind(&mut self, frames: u64) -> Result<u64, AlsaError> {
        if frames == 0 {
            return Ok(0);
        }
        // SAFETY: a plain call on the open PCM; alsa-lib bounds `frames` by what it can take
        // back and returns the count.
        let r = unsafe { snd_pcm_rewind(self.pcm, frames as Uframes) };
        if r < 0 {
            Err(AlsaError {
                what: "snd_pcm_rewind",
                code: r as i32,
            })
        } else {
            Ok(r as u64)
        }
    }

    /// Recovers from an underrun (`-EPIPE`) or suspend (`-ESTRPIPE`); the PCM is prepared again.
    pub fn recover(&mut self, e: &AlsaError) -> Result<(), AlsaError> {
        // SAFETY: a plain call on the open PCM; silent (we log ourselves).
        check("snd_pcm_recover", unsafe {
            snd_pcm_recover(self.pcm, e.code, 1)
        })
        .map(|_| ())
    }

    /// Waits until the PCM can take a period, at most `timeout`.
    pub fn wait(&mut self, timeout: Duration) {
        // SAFETY: a plain call on the open PCM; errors show up in the next status.
        unsafe { snd_pcm_wait(self.pcm, timeout.as_millis().min(1000) as c_int) };
    }

    pub fn status(&mut self) -> Result<PcmStatus, AlsaError> {
        // SAFETY: `status` is our block; the getters read it.
        unsafe {
            check("snd_pcm_status", snd_pcm_status(self.pcm, self.status))?;
            let mut ts = Timespec::default();
            snd_pcm_status_get_htstamp(self.status, &mut ts);
            let state = match snd_pcm_status_get_state(self.status) {
                STATE_PREPARED => PcmState::Prepared,
                STATE_RUNNING => PcmState::Running,
                STATE_XRUN => PcmState::Xrun,
                STATE_PAUSED => PcmState::Paused,
                STATE_SUSPENDED => PcmState::Suspended,
                STATE_DISCONNECTED => PcmState::Disconnected,
                s => PcmState::Other(s),
            };
            Ok(PcmStatus {
                state,
                delay_frames: snd_pcm_status_get_delay(self.status) as i64,
                avail_frames: snd_pcm_status_get_avail(self.status) as u64,
                tstamp_us: ts.tv_sec * 1_000_000 + ts.tv_nsec / 1000,
            })
        }
    }
}

impl Drop for Pcm {
    fn drop(&mut self) {
        // SAFETY: the PCM and status block are ours, released once.
        unsafe {
            snd_pcm_drop(self.pcm);
            snd_pcm_close(self.pcm);
            snd_pcm_status_free(self.status);
        }
    }
}

/// Reads a card's ELD (control "ELD", PCM interface, device 0), the sink's audio capabilities
/// as the HDMI driver read them from the EDID. `card` is the card id ("vc4hdmi0").
pub fn read_eld(card: &str) -> Result<Vec<u8>, AlsaError> {
    let name = CString::new(format!("hw:CARD={card}")).map_err(|_| AlsaError {
        what: "card name",
        code: -22,
    })?;
    let mut ctl = ptr::null_mut();
    // SAFETY: `ctl` is filled on success; the name is NUL-terminated; mode 0 is blocking reads.
    check("snd_ctl_open", unsafe {
        snd_ctl_open(&mut ctl, name.as_ptr(), 0)
    })?;
    struct Ctl(*mut SndCtl);
    impl Drop for Ctl {
        fn drop(&mut self) {
            // SAFETY: opened above, closed once.
            unsafe { snd_ctl_close(self.0) };
        }
    }
    let ctl = Ctl(ctl);
    let id = block(
        "snd_ctl_elem_id_malloc",
        snd_ctl_elem_id_malloc,
        snd_ctl_elem_id_free,
    )?;
    let info = block(
        "snd_ctl_elem_info_malloc",
        snd_ctl_elem_info_malloc,
        snd_ctl_elem_info_free,
    )?;
    let value = block(
        "snd_ctl_elem_value_malloc",
        snd_ctl_elem_value_malloc,
        snd_ctl_elem_value_free,
    )?;
    // SAFETY: all blocks are allocated; the name is a static C string; the bytes pointer
    // returned by get_bytes points into `value`, valid for `count` bytes (the element's size
    // from its info), and is copied before `value` is freed.
    unsafe {
        snd_ctl_elem_id_set_interface(id.ptr, CTL_ELEM_IFACE_PCM);
        snd_ctl_elem_id_set_name(id.ptr, c"ELD".as_ptr());
        snd_ctl_elem_id_set_device(id.ptr, 0);
        snd_ctl_elem_info_set_id(info.ptr, id.ptr);
        check("ELD info", snd_ctl_elem_info(ctl.0, info.ptr))?;
        let count = (snd_ctl_elem_info_get_count(info.ptr) as usize).min(512);
        snd_ctl_elem_value_set_id(value.ptr, id.ptr);
        check("ELD read", snd_ctl_elem_read(ctl.0, value.ptr))?;
        let bytes = snd_ctl_elem_value_get_bytes(value.ptr).cast::<u8>();
        if bytes.is_null() {
            return Ok(Vec::new());
        }
        Ok(std::slice::from_raw_parts(bytes, count).to_vec())
    }
}
