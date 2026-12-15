// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The UI's plane as the front end gets it (`tern_api::plane::Plane`): the display's UI
//! surface (`Display::ui_surface`, `submit_ui`, `hide_ui`), lent to the UI's thread. The
//! display stays the core's: the screen thread opens it, its player sets the modes, and the
//! one commit path carries the video, the subtitles and the UI. The UI gets no `Display`,
//! only this, through a slot the main loop fills once the display is open and empties
//! before it closes.
//!
//! Every call here may wait on the display's lock (held through a modeset) or for a flip:
//! they run on the UI's thread, never on the main loop.
//!
//! The GPU path (`tern_api::plane::gpu`, ADR-0012 points 2 and 3) is the display's
//! (`Display::gpu_lend`, `gpu_submit`, `gpu_next`; `tern_display`'s `display::gpu` has the
//! rules); here its ids are made to hold across displays: a display numbers its set and its
//! flips from 1, and the plane adds what the displays before it reached, so a set id rises and
//! a flip's sequence never goes back for the UI. The display's going (the slot emptied, or
//! another display in it) revokes the set lent from it (`Revoke::Closed`). The plane's end
//! (the front end gone) gives the buffers back to the CPU path.

use std::cell::Cell;
use std::collections::VecDeque;
use std::os::fd::OwnedFd;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use tern_api::display::Mode;
use tern_api::plane::gpu::{
    BufferId, BufferInfo, BufferSet, Flip, Format, GpuCounters, GpuEvent, GpuPlane, LentBuffer,
    Modifier, Output, Release, Revoke, SetId, Submit, SubmitError, Target,
};
use tern_api::plane::tap::{
    PictureId, TapColour, TapCrop, TapError, TapEvent, TapFrame, TapId, TapObject, TapPlane,
    Unavailable,
};
use tern_api::plane::{Frame, Plane, PlaneError, PlaneInfo, Presented, Transfer};
use tern_display::{
    Display, DisplayError, GpuEvent as DisplayEvent, GpuFlip, GpuLendError, GpuOutput, GpuRelease,
    GpuSubmitError, GpuTarget, TapNews, TapRefused, TapUnavailable, UiTransfer,
};
use tern_input::monotonic_now;

/// How long [`GpuPlane::next`] waits on the display at a time: between two waits it looks
/// whether the display is still the one the set was lent from.
const NEXT_SLICE: Duration = Duration::from_millis(50);

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("tern-shell: screen: {}", format!($($arg)*)) };
}

/// The UI's drawing curve for the display's output.
pub(crate) fn transfer_of(t: UiTransfer) -> Transfer {
    match t {
        UiTransfer::Sdr => Transfer::Sdr,
        UiTransfer::Pq => Transfer::Pq,
        UiTransfer::Hlg => Transfer::Hlg,
    }
}

/// The display while the UI may draw on it: set when it opens, taken before it closes.
#[derive(Clone, Default)]
pub(crate) struct PlaneSlot(Arc<Mutex<Option<Arc<Display>>>>);

impl PlaneSlot {
    fn lock(&self) -> MutexGuard<'_, Option<Arc<Display>>> {
        // held only to clone or set the handle: nothing panics under it
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn set(&self, display: Arc<Display>) {
        *self.lock() = Some(display);
    }

    pub(crate) fn clear(&self) {
        *self.lock() = None;
    }

    fn display(&self) -> Result<Arc<Display>, PlaneError> {
        self.lock().clone().ok_or(PlaneError::NotReady)
    }
}

/// What the plane has done (for the tests: frames shown, times taken off).
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PlaneCounts {
    pub(crate) frames: u64,
    pub(crate) hides: u64,
}

/// The display the GPU path is on, and where its ids start.
struct Bound {
    display: Weak<Display>,
    /// Added to the display's set ids and flip sequences.
    set_base: u64,
    seq_base: u64,
    /// The display's set, once lent.
    lent: Option<u64>,
    /// Added to the display's tap and picture ids.
    tap_base: u64,
    picture_base: u64,
    /// The taps the UI holds (the UI's ids), revoked if the display goes.
    taps: Vec<u64>,
}

/// The GPU path's ids across displays (the module's comment).
#[derive(Default)]
struct GpuIds {
    bound: Option<Bound>,
    /// The highest set id and flip sequence the UI was given.
    last_set: u64,
    last_seq: Cell<u64>,
    /// The bound display's counts as last read, and the counts of the displays before it.
    seen: Cell<tern_display::GpuCounters>,
    before: GpuCounters,
    /// Revocations to tell before anything else.
    revoked: VecDeque<GpuEvent>,
    /// The highest tap and picture ids the UI was given.
    last_tap: u64,
    last_picture: Cell<u64>,
}

/// The front end's plane: the display in the slot, its buffers `size` (the settings'
/// `ui_size`, `TERN_UI_SIZE`, which the display's plane scales to the mode).
pub(crate) struct HostPlane {
    slot: PlaneSlot,
    size: (u32, u32),
    gpu: GpuIds,
    #[cfg(test)]
    pub(crate) counts: Arc<Mutex<PlaneCounts>>,
}

impl HostPlane {
    pub(crate) fn new(slot: PlaneSlot, size: (u32, u32)) -> HostPlane {
        HostPlane {
            slot,
            size,
            gpu: GpuIds::default(),
            #[cfg(test)]
            counts: Arc::default(),
        }
    }

    /// The display in the slot, the GPU path bound to it: a display gone (or another in its
    /// place) revokes the set lent from it.
    fn bind(&mut self) -> Option<Arc<Display>> {
        let current = self.slot.display().ok();
        let same = match (&self.gpu.bound, &current) {
            (Some(b), Some(d)) => std::ptr::eq(b.display.as_ptr(), Arc::as_ptr(d)),
            _ => false,
        };
        if !same {
            if let Some(b) = self.gpu.bound.take() {
                // the taps first: their frames went with the display
                for tap in b.taps {
                    self.gpu
                        .revoked
                        .push_back(GpuEvent::Video(TapEvent::Revoked { tap: TapId(tap) }));
                }
                if let Some(set) = b.lent {
                    log!("GPU path: the display went; the UI's buffer set is revoked");
                    self.gpu.revoked.push_back(GpuEvent::Revoked {
                        set: SetId(b.set_base + set),
                        why: Revoke::Closed,
                    });
                }
                self.gpu.before = add(self.gpu.before, counters_of(self.gpu.seen.take()));
            }
            if let Some(d) = &current {
                self.gpu.bound = Some(Bound {
                    display: Arc::downgrade(d),
                    set_base: self.gpu.last_set,
                    seq_base: self.gpu.last_seq.get(),
                    lent: None,
                    tap_base: self.gpu.last_tap,
                    picture_base: self.gpu.last_picture.get(),
                    taps: Vec::new(),
                });
            }
        }
        current
    }

    /// The bound display's flip base, if `display` is it; else what a new binding would take.
    fn seq_base(&self, display: &Arc<Display>) -> u64 {
        match &self.gpu.bound {
            Some(b) if std::ptr::eq(b.display.as_ptr(), Arc::as_ptr(display)) => b.seq_base,
            _ => self.gpu.last_seq.get(),
        }
    }

    fn flip(&self, base: u64, f: GpuFlip) -> Flip {
        let sequence = base + f.sequence;
        if sequence > self.gpu.last_seq.get() {
            self.gpu.last_seq.set(sequence);
        }
        Flip {
            sequence,
            at: Duration::from_micros(f.time_us.max(0) as u64),
            period: Duration::from_nanos(f.period_ns),
        }
    }

    fn picture(&self, base: u64, picture: u64) -> PictureId {
        let id = base + picture;
        if id > self.gpu.last_picture.get() {
            self.gpu.last_picture.set(id);
        }
        PictureId(id)
    }

    /// A display's event as the UI's.
    fn event(&mut self, e: DisplayEvent) -> GpuEvent {
        let (set_base, seq_base) = self
            .gpu
            .bound
            .as_ref()
            .map_or((0, 0), |b| (b.set_base, b.seq_base));
        let id = |set: u64, index: u32| BufferId {
            set: SetId(set_base + set),
            index,
        };
        match e {
            DisplayEvent::Shown {
                set,
                index,
                flip,
                late_by,
            } => GpuEvent::Shown {
                buffer: id(set, index),
                flip: self.flip(seq_base, flip),
                late_by,
            },
            DisplayEvent::Released { set, index, why } => GpuEvent::Released {
                buffer: id(set, index),
                why: release_of(why),
            },
            DisplayEvent::Output(o) => GpuEvent::Output(output_of(&o)),
            DisplayEvent::Video(news) => GpuEvent::Video(match news {
                TapNews::Picture { picture, flip } => {
                    let picture_base = self.gpu.bound.as_ref().map_or(0, |b| b.picture_base);
                    TapEvent::Picture {
                        picture: self.picture(picture_base, picture),
                        flip: self.flip(seq_base, flip),
                    }
                }
                TapNews::Stopped => TapEvent::Stopped,
                TapNews::Unavailable(why) => TapEvent::Unavailable(unavailable_of(why)),
                TapNews::Revoked { tap } => {
                    let tap_base = self.gpu.bound.as_ref().map_or(0, |b| b.tap_base);
                    let tap = tap_base + tap;
                    if let Some(b) = self.gpu.bound.as_mut() {
                        b.taps.retain(|&t| t != tap);
                    }
                    TapEvent::Revoked { tap: TapId(tap) }
                }
            }),
        }
    }

    #[cfg(test)]
    fn count(&self, f: impl FnOnce(&mut PlaneCounts)) {
        f(&mut self.counts.lock().unwrap_or_else(|p| p.into_inner()));
    }
}

fn unavailable_of(u: TapUnavailable) -> Unavailable {
    match u {
        TapUnavailable::Software => Unavailable::Software,
        TapUnavailable::NoRoom => Unavailable::NoRoom,
    }
}

fn release_of(r: GpuRelease) -> Release {
    match r {
        GpuRelease::OffScreen => Release::OffScreen,
        GpuRelease::Replaced => Release::Replaced,
        GpuRelease::Hidden => Release::Hidden,
        GpuRelease::Refused { errno } => Release::Refused { errno },
    }
}

fn output_of(o: &GpuOutput) -> Output {
    Output {
        mode: Mode {
            width: o.mode.hdisplay,
            height: o.mode.vdisplay,
            millihertz: o.mode.refresh_millihertz(),
        },
        period: Duration::from_nanos(o.period_ns),
        transfer: transfer_of(o.transfer),
    }
}

fn counters_of(c: tern_display::GpuCounters) -> GpuCounters {
    GpuCounters {
        submitted: c.submitted,
        shown: c.shown,
        late: c.late,
        replaced: c.replaced,
        refused: c.refused,
    }
}

fn add(a: GpuCounters, b: GpuCounters) -> GpuCounters {
    GpuCounters {
        submitted: a.submitted + b.submitted,
        shown: a.shown + b.shown,
        late: a.late + b.late,
        replaced: a.replaced + b.replaced,
        refused: a.refused + b.refused,
    }
}

/// A display's error as the plane's: its words go to the journal here.
fn plane_error(e: &DisplayError) -> PlaneError {
    match e {
        DisplayError::Busy => PlaneError::Busy,
        DisplayError::Io(_, err) | DisplayError::Rejected(_, err) => PlaneError::Failed {
            errno: err.raw_os_error(),
        },
        DisplayError::NoConnector { .. }
        | DisplayError::NoCrtc
        | DisplayError::NoPlane(_)
        | DisplayError::NoHdrProperty
        | DisplayError::Unsupported(_) => PlaneError::Failed { errno: None },
    }
}

impl Plane for HostPlane {
    fn info(&self) -> Option<PlaneInfo> {
        let display = self.slot.display().ok()?;
        Some(PlaneInfo {
            width: self.size.0,
            height: self.size.1,
            transfer: transfer_of(display.ui_transfer()),
        })
    }

    fn present(
        &mut self,
        draw: &mut dyn FnMut(&mut Frame<'_>) -> bool,
    ) -> Result<Presented, PlaneError> {
        let display = self.slot.display()?;
        let transfer = transfer_of(display.ui_transfer());
        let Some(mut surface) = display.ui_surface() else {
            return Err(PlaneError::Busy);
        };
        let (w, h, stride) = (surface.width(), surface.height(), surface.stride());
        let show = match Frame::new(surface.pixels(), w, h, stride, transfer) {
            Some(mut frame) => draw(&mut frame),
            None => {
                log!("the UI buffer doesn't hold its frame ({w}x{h}, stride {stride})");
                return Err(PlaneError::Failed { errno: None });
            }
        };
        if !show {
            // the surface goes back unshown when dropped
            drop(surface);
            return Ok(Presented::new(false, monotonic_now()));
        }
        match display.submit_ui(surface) {
            Ok(()) => {
                #[cfg(test)]
                self.count(|c| c.frames += 1);
                // what the display says of the frame today: that it took it
                Ok(Presented::new(true, monotonic_now()))
            }
            Err(e) => {
                log!("UI submit failed: {e}");
                Err(plane_error(&e))
            }
        }
    }

    fn hide(&mut self) -> Result<(), PlaneError> {
        let display = self.slot.display()?;
        match display.hide_ui() {
            Ok(()) => {
                #[cfg(test)]
                self.count(|c| c.hides += 1);
                Ok(())
            }
            Err(e) => {
                log!("taking the UI plane off failed: {e}");
                Err(plane_error(&e))
            }
        }
    }

    fn gpu(&mut self) -> Option<&mut dyn GpuPlane> {
        Some(self)
    }
}

impl GpuPlane for HostPlane {
    fn lend(&mut self) -> Result<BufferSet, PlaneError> {
        let display = self.bind().ok_or(PlaneError::NotReady)?;
        let lent = display.gpu_lend().map_err(|e| {
            log!("lending the UI buffers to the GPU front end failed: {e:?}");
            match e {
                GpuLendError::NoPlane => PlaneError::Failed { errno: None },
                GpuLendError::Busy => PlaneError::Busy,
                GpuLendError::Export(err) => PlaneError::Failed {
                    errno: err.raw_os_error(),
                },
            }
        })?;
        let Some(b) = self.gpu.bound.as_mut() else {
            return Err(PlaneError::NotReady);
        };
        b.lent = Some(lent.set);
        let set = SetId(b.set_base + lent.set);
        self.gpu.last_set = self.gpu.last_set.max(set.0);
        let buffers = lent
            .buffers
            .into_iter()
            .map(|buf| LentBuffer {
                info: BufferInfo {
                    id: BufferId {
                        set,
                        index: buf.index,
                    },
                    width: buf.width,
                    height: buf.height,
                    format: Format::Argb8888,
                    modifier: Modifier::Linear,
                    offset: 0,
                    pitch: buf.pitch,
                },
                fd: buf.fd,
            })
            .collect();
        Ok(BufferSet { set, buffers })
    }

    fn submit(&mut self, submit: Submit) -> Result<(), SubmitError> {
        let Submit {
            buffer,
            fence,
            target,
        } = submit;
        // the fence is the core's from here: a refusal drops (closes) it
        let display = self.bind().ok_or(SubmitError::NotReady)?;
        let Some(b) = self.gpu.bound.as_ref() else {
            return Err(SubmitError::NotReady);
        };
        if buffer.set.0 == 0 {
            return Err(SubmitError::Unknown);
        }
        if buffer.set.0 <= b.set_base {
            return Err(SubmitError::Revoked);
        }
        let target = match target {
            Target::Next => GpuTarget::Next,
            Target::Flip { sequence } => GpuTarget::Flip(sequence.saturating_sub(b.seq_base)),
        };
        let out = display
            .gpu_submit(buffer.set.0 - b.set_base, buffer.index, fence, target)
            .map_err(|e| match e {
                GpuSubmitError::NotLent | GpuSubmitError::Unknown => SubmitError::Unknown,
                GpuSubmitError::Revoked => SubmitError::Revoked,
                GpuSubmitError::InUse => SubmitError::InUse,
            });
        self.gpu.seen.set(display.gpu_counters());
        out
    }

    fn next(&mut self, timeout: Option<Duration>) -> Option<GpuEvent> {
        let deadline = timeout.map(|t| Instant::now() + t);
        loop {
            if let Some(e) = self.gpu.revoked.pop_front() {
                return Some(e);
            }
            let display = self.bind();
            if let Some(e) = self.gpu.revoked.pop_front() {
                return Some(e);
            }
            let slice = deadline.map_or(NEXT_SLICE, |d| {
                d.saturating_duration_since(Instant::now()).min(NEXT_SLICE)
            });
            match display {
                Some(d) => {
                    let e = d.gpu_next(Some(slice));
                    // counted now: the display may be gone at the next call
                    self.gpu.seen.set(d.gpu_counters());
                    // not held while the UI works: the display closes when the loop lets go
                    drop(d);
                    if let Some(e) = e {
                        return Some(self.event(e));
                    }
                }
                None => std::thread::sleep(slice),
            }
            if deadline.is_some_and(|d| Instant::now() >= d) {
                return None;
            }
        }
    }

    fn output(&self) -> Option<Output> {
        let display = self.slot.display().ok()?;
        Some(output_of(&display.gpu_output()))
    }

    fn last_flip(&self) -> Option<Flip> {
        let display = self.slot.display().ok()?;
        let f = display.gpu_last_flip()?;
        Some(self.flip(self.seq_base(&display), f))
    }

    fn counters(&self) -> GpuCounters {
        let Some(display) = self.slot.display().ok() else {
            return add(self.gpu.before, counters_of(self.gpu.seen.get()));
        };
        let bound = self
            .gpu
            .bound
            .as_ref()
            .is_some_and(|b| std::ptr::eq(b.display.as_ptr(), Arc::as_ptr(&display)));
        if bound {
            self.gpu.seen.set(display.gpu_counters());
        }
        add(self.gpu.before, counters_of(self.gpu.seen.get()))
    }

    fn set_tap(&mut self, on: bool) -> bool {
        let Some(display) = self.bind() else {
            return false;
        };
        // the tap goes with the set: only on the display the set was lent from
        if on && self.gpu.bound.as_ref().is_none_or(|b| b.lent.is_none()) {
            return false;
        }
        let now = display.tap_set(on);
        if !on && let Some(b) = self.gpu.bound.as_mut() {
            // the display tells each hold it revoked; none is held after
            b.taps.clear();
        }
        now
    }

    fn tap(&mut self) -> Result<TapFrame, TapError> {
        let display = self.bind().ok_or(TapError::NotReady)?;
        let t = display.tap().map_err(|e| match e {
            TapRefused::Off => TapError::Off,
            TapRefused::NoPicture => TapError::NoPicture,
            TapRefused::Unavailable(why) => TapError::Unavailable(unavailable_of(why)),
            TapRefused::Limit => TapError::Limit,
            TapRefused::Failed(err) => TapError::Failed {
                errno: err.raw_os_error(),
            },
        })?;
        let Some(b) = self.gpu.bound.as_ref() else {
            // the display bound above: not reached; the hold goes back
            display.untap(t.tap, None);
            return Err(TapError::NotReady);
        };
        let (tap_base, picture_base, seq_base) = (b.tap_base, b.picture_base, b.seq_base);
        let tap = TapId(tap_base + t.tap);
        self.gpu.last_tap = self.gpu.last_tap.max(tap.0);
        if let Some(b) = self.gpu.bound.as_mut() {
            b.taps.push(tap.0);
        }
        Ok(TapFrame {
            tap,
            picture: self.picture(picture_base, t.picture),
            fourcc: t.format,
            modifier: t.modifier,
            width: t.width,
            height: t.height,
            crop: TapCrop {
                left: t.crop_left,
                top: t.crop_top,
                width: t.crop_width,
                height: t.crop_height,
            },
            pixel_aspect: t.sar,
            objects: t
                .objects
                .into_iter()
                .map(|o| TapObject {
                    fd: o.fd,
                    size: o.size,
                })
                .collect(),
            planes: t
                .planes
                .iter()
                .map(|p| TapPlane {
                    object: u32::try_from(p.object).unwrap_or(u32::MAX),
                    offset: p.offset,
                    pitch: p.pitch,
                })
                .collect(),
            colour: TapColour {
                tags: crate::api::colour_tags(t.colour),
                hdr: t.hdr.map(crate::api::hdr_metadata),
            },
            shown: self.flip(seq_base, t.shown),
        })
    }

    fn untap(&mut self, tap: TapId, fence: Option<OwnedFd>) {
        let Some(display) = self.bind() else {
            return;
        };
        let Some(b) = self.gpu.bound.as_mut() else {
            return;
        };
        // a tap of a display before this one: its frames went with it
        if tap.0 <= b.tap_base {
            return;
        }
        b.taps.retain(|&t| t != tap.0);
        display.untap(tap.0 - b.tap_base, fence);
    }
}

impl Drop for HostPlane {
    /// The front end is gone: its buffers go back to the CPU path (a text UI after it).
    fn drop(&mut self) {
        if let Some(b) = self.gpu.bound.take()
            && b.lent.is_some()
            && let Some(display) = b.display.upgrade()
        {
            display.gpu_return();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_display_error_is_the_plane_s() {
        assert_eq!(plane_error(&DisplayError::Busy), PlaneError::Busy);
        let rejected = DisplayError::Rejected("commit", std::io::Error::from_raw_os_error(22));
        assert_eq!(
            plane_error(&rejected),
            PlaneError::Failed { errno: Some(22) }
        );
        assert_eq!(
            plane_error(&DisplayError::NoPlane("overlay")),
            PlaneError::Failed { errno: None }
        );
    }

    /// A display on the fake Pi, in 1080p60, its UI buffers 64x36.
    fn fake_display() -> Arc<Display> {
        let mode = tern_core::mode::ModeTiming {
            clock_khz: 148_500,
            hdisplay: 1920,
            hsync_start: 2008,
            hsync_end: 2052,
            htotal: 2200,
            vdisplay: 1080,
            vsync_start: 1084,
            vsync_end: 1089,
            vtotal: 1125,
            name: "1920x1080".into(),
            ..Default::default()
        };
        let (dev, _state) = tern_display::fake::FakeDevice::pi5(vec![mode], 0, None);
        let cfg = tern_display::DisplayConfig {
            connector: "HDMI-A-1".into(),
            video_plane: tern_core::settings::VideoPlane::Primary,
            ui_size: (64, 36),
            ui_mode: None,
            sdr_colorspace: "Default".into(),
            sdr_max_bpc: 8,
            idle_vblank: tern_core::settings::IdleVblank::Sequence,
            trace: false,
            edid_recheck: Duration::ZERO,
        };
        Arc::new(Display::with_device(Box::new(dev), cfg).expect("the fake display"))
    }

    const WAIT: Option<Duration> = Some(Duration::from_millis(200));

    #[test]
    fn the_gpu_path_lends_the_display_s_buffers_and_the_text_path_waits() {
        let slot = PlaneSlot::default();
        slot.set(fake_display());
        let mut plane = HostPlane::new(slot.clone(), (64, 36));
        // the text path first, as a text UI draws
        assert!(plane.present(&mut |_| true).is_ok());
        let gpu = plane.gpu().expect("the host offers the GPU path");
        let set = gpu.lend().expect("lent");
        assert_eq!(set.set, SetId(1));
        assert_eq!(set.buffers.len(), 3);
        let info = set.buffers[0].info;
        assert_eq!((info.width, info.height, info.pitch), (64, 36, 256));
        assert_eq!(
            (info.format, info.modifier),
            (Format::Argb8888, Modifier::Linear)
        );
        // while lent, the text path is refused
        assert_eq!(plane.present(&mut |_| true), Err(PlaneError::Busy));
        // the text path's frame on screen is the core's until it goes off it
        let gpu = plane.gpu().expect("the GPU path");
        let on_screen = (0..3)
            .map(|index| BufferId {
                set: set.set,
                index,
            })
            .find(|&b| {
                gpu.submit(Submit {
                    buffer: b,
                    fence: None,
                    target: Target::Next,
                }) == Err(SubmitError::InUse)
            });
        let Some(on_screen) = on_screen else {
            panic!("the text path's frame is on screen")
        };
        gpu.submit(Submit {
            buffer: BufferId {
                set: set.set,
                index: (on_screen.index + 1) % 3,
            },
            fence: None,
            target: Target::Next,
        })
        .expect("taken");
        let mut saw = Vec::new();
        while let Some(e) = gpu.next(Some(Duration::from_millis(20))) {
            saw.push(e);
        }
        assert!(matches!(
            saw.first(),
            Some(GpuEvent::Shown { late_by: 0, .. })
        ));
        assert!(saw.iter().any(|e| matches!(
            e,
            GpuEvent::Released { buffer, why: Release::OffScreen } if *buffer == on_screen
        )));
        let flip = gpu.last_flip().expect("a flip");
        assert!(flip.sequence >= 1);
        assert_eq!(flip.period, Duration::from_nanos(16_666_667));
        let out = gpu.output().expect("an output");
        assert_eq!(
            (out.mode.width, out.mode.height, out.mode.millihertz),
            (1920, 1080, 60_000)
        );
        assert_eq!(gpu.counters().shown, 1);
        // the GPU front end goes: the text path works again
        drop(plane);
        let mut text = HostPlane::new(slot, (64, 36));
        assert!(text.present(&mut |_| true).is_ok());
    }

    #[test]
    fn the_display_going_revokes_the_set_and_ids_go_on_rising() {
        let slot = PlaneSlot::default();
        slot.set(fake_display());
        let mut plane = HostPlane::new(slot.clone(), (64, 36));
        let gpu = plane.gpu().expect("the GPU path");
        let first = gpu.lend().expect("lent").set;
        gpu.submit(Submit {
            buffer: BufferId {
                set: first,
                index: 0,
            },
            fence: None,
            target: Target::Next,
        })
        .expect("taken");
        let before = match gpu.next(WAIT) {
            Some(GpuEvent::Shown { flip, .. }) => flip.sequence,
            other => panic!("not shown: {other:?}"),
        };
        slot.clear();
        assert_eq!(
            gpu.next(WAIT),
            Some(GpuEvent::Revoked {
                set: first,
                why: Revoke::Closed
            })
        );
        assert_eq!(gpu.lend().map(|s| s.set), Err(PlaneError::NotReady));
        assert_eq!(gpu.next(Some(Duration::from_millis(10))), None);
        // another display: a newer set, its flips after the old one's
        slot.set(fake_display());
        let second = gpu.lend().expect("lent again").set;
        assert!(second > first);
        let old = gpu.submit(Submit {
            buffer: BufferId {
                set: first,
                index: 1,
            },
            fence: None,
            target: Target::Next,
        });
        assert_eq!(old, Err(SubmitError::Revoked));
        gpu.submit(Submit {
            buffer: BufferId {
                set: second,
                index: 1,
            },
            fence: None,
            target: Target::Next,
        })
        .expect("taken");
        match gpu.next(WAIT) {
            Some(GpuEvent::Shown { buffer, flip, .. }) => {
                assert_eq!(buffer.set, second);
                assert!(flip.sequence > before);
            }
            other => panic!("not shown: {other:?}"),
        }
        assert_eq!(gpu.counters().submitted, 2);
    }

    /// A decoder's frame with room for the tap, its dma-buf a pipe's read end.
    struct Picture {
        desc: tern_display::PrimeDesc,
        _fd: OwnedFd,
    }

    impl tern_display::PrimeFrame for Picture {
        fn desc(&self) -> &tern_display::PrimeDesc {
            &self.desc
        }
        fn holdable(&self) -> tern_display::Holdable {
            tern_display::Holdable::Yes
        }
    }

    fn picture() -> Box<dyn tern_display::PrimeFrame> {
        use std::os::fd::AsRawFd;
        use tern_display::formats;
        let (read, _write) = std::io::pipe().expect("a pipe");
        let fd: OwnedFd = read.into();
        Box::new(Picture {
            desc: tern_display::PrimeDesc {
                objects: vec![tern_display::PrimeObject {
                    fd: fd.as_raw_fd(),
                    size: 3_200_000,
                    modifier: formats::sand128_col_height(1088),
                }],
                format: formats::NV12,
                planes: vec![
                    tern_display::PrimePlane {
                        object: 0,
                        offset: 0,
                        pitch: 1920,
                    },
                    tern_display::PrimePlane {
                        object: 0,
                        offset: 1088 * 128,
                        pitch: 1920,
                    },
                ],
                width: 1920,
                height: 1080,
                crop_left: 0,
                crop_top: 0,
                sar: (1, 1),
                encoding: tern_display::ColorEncoding::Bt709,
                range: tern_display::ColorRange::Limited,
            },
            _fd: fd,
        })
    }

    fn drain(gpu: &mut dyn GpuPlane) -> Vec<GpuEvent> {
        std::iter::from_fn(|| gpu.next(Some(Duration::ZERO))).collect()
    }

    #[test]
    fn the_tap_lends_the_frame_on_screen_and_the_display_going_revokes_it() {
        let slot = PlaneSlot::default();
        let display = fake_display();
        slot.set(display.clone());
        let mut plane = HostPlane::new(slot.clone(), (64, 36));
        // the API's bound is the display's (and so the decoder's frames more)
        assert_eq!(tern_api::plane::tap::MAX_TAPS, tern_display::TAP_HOLD);
        let gpu = plane.gpu().expect("the GPU path");
        assert!(!gpu.set_tap(true), "no set lent: no tap");
        gpu.lend().expect("lent");
        assert!(gpu.set_tap(true));
        assert_eq!(drain(gpu), vec![GpuEvent::Video(TapEvent::Stopped)]);
        assert_eq!(gpu.tap().map(|t| t.tap), Err(TapError::NoPicture));
        let req = tern_display::OutputRequest {
            mode: display.output().mode,
            dynamic: tern_core::status::Dynamic::Sdr,
            hdr: None,
            max_bpc: 8,
            colorspace: "Default".into(),
        };
        display.set_output(&req, Some(picture())).expect("set");
        display
            .wait_event(Duration::from_millis(100))
            .expect("an event");
        let first = match drain(gpu).as_slice() {
            [GpuEvent::Video(TapEvent::Picture { picture, .. })] => *picture,
            other => panic!("{other:?}"),
        };
        let t = gpu.tap().expect("a picture");
        assert_eq!(t.picture, first);
        assert_eq!(t.fourcc, tern_display::formats::NV12);
        assert_eq!(t.planes[1].offset, 1088 * 128);
        assert_eq!(
            t.colour.tags.matrix,
            tern_api::playback::status::Matrix::Bt709
        );
        assert_eq!(t.crop.width, 1920);
        // the display goes with the tap held: revoked, then the set
        drop(display);
        slot.set(fake_display());
        let gpu = plane.gpu().expect("the GPU path");
        let told = drain(gpu);
        assert_eq!(
            told.first(),
            Some(&GpuEvent::Video(TapEvent::Revoked { tap: t.tap }))
        );
        assert!(matches!(
            told.get(1),
            Some(GpuEvent::Revoked {
                why: Revoke::Closed,
                ..
            })
        ));
        // the tap goes with the set; given back after: harmless
        gpu.untap(t.tap, None);
        assert_eq!(gpu.tap().map(|t| t.tap), Err(TapError::Off));
    }

    #[test]
    fn no_display_no_drawing() {
        let mut plane = HostPlane::new(PlaneSlot::default(), (1920, 1080));
        assert_eq!(plane.info(), None);
        let mut called = false;
        let out = plane.present(&mut |_| {
            called = true;
            true
        });
        assert_eq!(out, Err(PlaneError::NotReady));
        assert!(!called);
        assert_eq!(plane.hide(), Err(PlaneError::NotReady));
    }
}
