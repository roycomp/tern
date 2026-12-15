// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The UI's plane for a front end that draws with the GPU (ADR-0012, points 2 and 3): the
//! core lends the plane's buffers as dma-bufs, the UI renders into them and hands each back
//! with a fence, and the core shows only finished frames.
//!
//! The path, on the UI's thread:
//!
//! 1. [`GpuPlane::lend`] lends the plane's buffer set ([`BufferSet`]): a few buffers of the
//!    plane's size, each a dma-buf fd with its format, modifier, offset and pitch. The UI
//!    imports each once (an EGLImage, a render target) and renders straight into it, never
//!    reading it back (ADR-0012: a read costs a full-frame copy; blur from targets of its own).
//! 2. [`GpuPlane::submit`] hands back a rendered buffer with the GPU's fence for it and the
//!    flip it is meant for ([`Submit`], [`Target`]). It never waits. The core looks at the
//!    fence without waiting: a finished buffer goes out with the next commit, an unfinished
//!    one waits and the frame on screen stays. A video frame is never held for the UI.
//! 3. [`GpuPlane::next`] tells what came of it ([`GpuEvent`]), in order: when each frame went
//!    on screen and how late ([`GpuEvent::Shown`], with its [`Flip`]: the time, the place in
//!    the flips, the refresh period), when a buffer is the UI's again
//!    ([`GpuEvent::Released`]), when the output changed ([`GpuEvent::Output`]), and when the
//!    set is gone and every import of it must be dropped ([`GpuEvent::Revoked`]).
//!
//! # Who owns a buffer, and when
//!
//! A lent buffer is the UI's to render into from [`GpuPlane::lend`] until it is submitted;
//! the core's from a successful [`GpuPlane::submit`] until the [`GpuEvent::Released`] that
//! names it (it may be waiting for its fence, in a commit, or scanned out: rendering into it
//! then tears what is on screen); the UI's again from that event on. A [`GpuEvent::Revoked`]
//! ends the whole set: none of its buffers is shown again, none may be submitted, and the UI
//! drops its imports of them (rendering into one is harmless, only wasted). A submission the
//! core refused ([`SubmitError`]) leaves the buffer where it was. One exception at the start:
//! a buffer the plane shows, or is about to show, when the set is first lent (the CPU path's
//! last frame) is the core's until the [`GpuEvent::Released`] that names it (submitting it is refused
//! [`SubmitError::InUse`] until then).
//!
//! A mode change keeps the set: the buffers are the plane's size, which the plane scales to
//! every mode, so the core only tells [`GpuEvent::Output`]. A set is revoked only when its
//! buffers themselves go (the display closing).
//!
//! The descriptors: each [`LentBuffer::fd`] is the UI's own (a duplicate the core made for
//! it): it closes it whenever it likes, usually right after importing it (an import keeps the
//! buffer's memory alive on its own). The core keeps its own reference to the buffer while it
//! may scan it out. A [`Submit::fence`] becomes the core's at the call, also when the call is
//! refused: the core closes it once the fence has signalled, or when it drops the submission.
//!
//! # Pacing
//!
//! The UI times its motion from the display's own flip times ([`Flip::at`], on the link's
//! clock, `CLOCK_MONOTONIC` on the box) and predicts the next from [`Flip::period`]: it runs
//! at the display's rate (24 Hz under a film). A UI late for its target is shown at the first
//! flip after its fence signals, and counted ([`GpuCounters::late`]); it is never a video
//! fault. With three buffers one is on screen, one may wait for its flip, and one is being
//! rendered.
//!
//! Events wait for the UI in order, bounded by what it has lent and submitted (each submitted
//! buffer gives at most a `Shown` and a `Released`; a set lent at most one `Revoked`); an
//! `Output` not yet read is replaced by a newer one.
//!
//! The CPU path ([`crate::plane::Plane::present`]) stays for the text UI. A front end uses
//! one of the two: while a set is lent, `present` is refused `Busy`. The plane is taken off
//! with [`crate::plane::Plane::hide`] on either path.

use std::os::fd::OwnedFd;
use std::time::Duration;

use crate::display::Mode;
use crate::plane::tap::{TapError, TapEvent, TapFrame, TapId};
use crate::plane::{PlaneError, Transfer};

/// A buffer set's id: a new one each time the core makes the plane's buffers again (a mode
/// change, the display opened again). Ids rise; a smaller one is an older set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SetId(pub u64);

/// A lent buffer: its set and its place in it (0, 1, 2 …).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BufferId {
    pub set: SetId,
    pub index: u32,
}

/// A buffer's pixel format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    /// DRM's `ARGB8888` (fourcc `AR24`): four bytes a pixel, blue, green, red, alpha in memory
    /// (a little-endian `0xAARRGGBB`), alpha premultiplied, all zero where the video shows.
    /// What the plane and the CPU path's [`crate::plane::Frame`] take.
    Argb8888,
}

impl Format {
    /// The DRM fourcc (`drm_fourcc.h`), as EGL's `EGL_LINUX_DRM_FOURCC_EXT` takes it.
    pub fn fourcc(self) -> u32 {
        match self {
            Format::Argb8888 => u32::from_le_bytes(*b"AR24"),
        }
    }
}

/// A buffer's layout in memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Modifier {
    /// `DRM_FORMAT_MOD_LINEAR`: rows one after another, [`BufferInfo::pitch`] bytes apart.
    Linear,
}

impl Modifier {
    /// The DRM modifier (`drm_fourcc.h`), as EGL's `EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT` and
    /// `_HI_EXT` take it.
    pub fn value(self) -> u64 {
        match self {
            Modifier::Linear => 0,
        }
    }
}

/// What a lent buffer is: what the UI needs to import its fd. One plane (one fd) a buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BufferInfo {
    pub id: BufferId,
    /// The plane's size ([`crate::plane::PlaneInfo`]), which the plane scales to the mode on
    /// screen keeping its aspect (a 1920×1080 UI fills a 2160p screen).
    pub width: u32,
    pub height: u32,
    pub format: Format,
    pub modifier: Modifier,
    /// Where the pixels start in the dma-buf, in bytes.
    pub offset: u32,
    /// Bytes from one row to the next (at least the width's bytes).
    pub pitch: u32,
}

/// A buffer lent to the UI: what it is, and a dma-buf fd of it that is the UI's own to close
/// (the module's comment, "Who owns a buffer").
#[derive(Debug)]
pub struct LentBuffer {
    pub info: BufferInfo,
    pub fd: OwnedFd,
}

/// The plane's buffers, all of them, lent at once for the UI to import once each.
#[derive(Debug)]
pub struct BufferSet {
    pub set: SetId,
    pub buffers: Vec<LentBuffer>,
}

/// The flip a submitted buffer is meant for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    /// The next refresh after the call ([`Flip::sequence`] one above the last flip's).
    Next,
    /// The refresh with this [`Flip::sequence`]: never shown before it; after it if its fence
    /// hasn't signalled by then (late). A UI drawing ahead names the flip it drew for.
    Flip { sequence: u64 },
}

/// A rendered buffer handed back to be shown.
#[derive(Debug)]
pub struct Submit {
    pub buffer: BufferId,
    /// A sync_file fd (EGL's `EGL_ANDROID_native_fence_sync`) that signals when the GPU has
    /// finished the buffer; none when it is finished already (the UI waited for it). The
    /// core's from the call on, refused or not (the module's comment).
    pub fence: Option<OwnedFd>,
    pub target: Target,
}

/// Why a submission was refused. The buffer stays the UI's; the fence was closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SubmitError {
    /// No display ([`crate::plane::PlaneEvent::Ready`] says when there is one again).
    NotReady,
    /// Its set was revoked: lend the current one.
    Revoked,
    /// No such buffer: a set never lent, or an index past the set's.
    Unknown,
    /// It is the core's now: submitted and not released yet (waiting, or on screen).
    InUse,
}

/// A refresh of the display, as its flip event tells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Flip {
    /// The display's count of refreshes: one more each refresh (more when refreshes passed
    /// unseen), never going back, across modes too.
    pub sequence: u64,
    /// When it happened (the start of scan-out), on the link's clock
    /// ([`crate::ui::Core::now`]).
    pub at: Duration,
    /// The refresh period in use: the next flip is due at `at + period`.
    pub period: Duration,
}

/// The output as the UI draws for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Output {
    /// The mode on screen (its rate rounded to a thousandth of a hertz).
    pub mode: Mode,
    /// Its exact refresh period, to the nanosecond.
    pub period: Duration,
    /// The curve to draw the colours through.
    pub transfer: Transfer,
}

/// Why a buffer is the UI's again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Release {
    /// It was on screen and no longer is: a newer frame took its place, or the plane was
    /// taken off ([`crate::plane::Plane::hide`]).
    OffScreen,
    /// Never shown: a newer submission took its place while it waited.
    Replaced,
    /// Never shown: the plane was taken off while it waited.
    Hidden,
    /// Never shown: the display refused its commit (the system's number where there is one;
    /// the core's journal has its words). The frame on screen stays.
    Refused { errno: Option<i32> },
}

/// Why a buffer set was revoked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Revoke {
    /// The output's mode changed and the core made the plane's buffers again
    /// ([`GpuEvent::Output`] follows). The core on the box keeps its buffers through every
    /// mode (the module's comment) and doesn't send it; a UI handles it as it does `Closed`
    /// and lends again.
    Mode,
    /// The display closed (the TV gone, the program stopping): nothing can be lent until
    /// [`crate::plane::PlaneEvent::Ready`].
    Closed,
}

/// What happened to the UI's plane on the GPU path, in the order it happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GpuEvent {
    /// `buffer` went on screen at `flip`, `late_by` refreshes after its target (0: on time).
    /// The buffer it replaced is released after this, at the same flip.
    Shown {
        buffer: BufferId,
        flip: Flip,
        late_by: u64,
    },
    /// `buffer` is the UI's again.
    Released { buffer: BufferId, why: Release },
    /// The output changed (its mode, its refresh, its curve), from the next flip on.
    Output(Output),
    /// The set is gone: drop every import of it, lend again ([`GpuPlane::lend`]). Its
    /// buffers waiting or on screen are not released one by one.
    Revoked { set: SetId, why: Revoke },
    /// The video tap's news ([`crate::plane::tap`]), while it is on.
    Video(TapEvent),
}

/// The GPU path's counts since the plane was made, for the UI's own overlay and the
/// journal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct GpuCounters {
    /// Submissions taken.
    pub submitted: u64,
    /// Frames shown.
    pub shown: u64,
    /// Frames shown after their target (ADR-0012: a late UI frame, never a video fault).
    pub late: u64,
    /// Frames replaced unshown by a newer one.
    pub replaced: u64,
    /// Frames whose commit the display refused.
    pub refused: u64,
}

/// The UI's plane for a GPU front end ([`crate::plane::Plane::gpu`]), driven from the UI's
/// thread (or the one thread it renders on). No call waits for a fence or a flip but
/// [`GpuPlane::next`], and that only as long as it is told; any call may wait for the
/// display's lock while a modeset holds it (a few hundred milliseconds, the screen dark
/// meanwhile).
pub trait GpuPlane: Send {
    /// Lends the current buffer set, with descriptors of the UI's own. Called once a set: at
    /// the start, and after each [`GpuEvent::Revoked`]; called again for the same set, it
    /// lends the same buffers with new descriptors, their states unchanged.
    /// [`PlaneError::NotReady`] with no display; [`PlaneError::Failed`] when the descriptors
    /// couldn't be made.
    fn lend(&mut self) -> Result<BufferSet, PlaneError>;

    /// Hands back a rendered buffer, to be shown at its target once its fence has signalled
    /// (the module's comment). A buffer waiting for its flip is replaced by this one (it is
    /// [`Release::Replaced`]). Never waits.
    fn submit(&mut self, submit: Submit) -> Result<(), SubmitError>;

    /// The next event, waiting up to `timeout` (none: until one comes); none when nothing
    /// came in time.
    fn next(&mut self, timeout: Option<Duration>) -> Option<GpuEvent>;

    /// The output now; none with no display.
    fn output(&self) -> Option<Output>;

    /// The last flip of the display, whether or not the UI's frame changed at it; none
    /// before the first.
    fn last_flip(&self) -> Option<Flip>;

    /// The counts so far.
    fn counters(&self) -> GpuCounters;

    /// Asks for the video tap (`on`) or gives it up ([`crate::plane::tap`]); whether it is on
    /// now. Off by default, and where the core doesn't offer it. It goes with the set: asked
    /// for with a set lent (none: `false`), off when the set is given back or revoked (asked
    /// for again with the next one). Turned off, the pictures held are revoked.
    fn set_tap(&mut self, on: bool) -> bool {
        let _ = on;
        false
    }

    /// Lends the video picture on screen ([`crate::plane::tap`]). Never waits.
    fn tap(&mut self) -> Result<TapFrame, TapError> {
        Err(TapError::Off)
    }

    /// Gives a tapped picture back, with the fence of the last GPU work that reads it (none:
    /// done reading); the core holds it until that has signalled, then lets the decoder have
    /// it. A tap revoked or unknown is ignored. Never waits.
    fn untap(&mut self, tap: TapId, fence: Option<OwnedFd>) {
        let _ = (tap, fence);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_format_and_layout_are_drm_s_numbers() {
        // drm_fourcc.h: DRM_FORMAT_ARGB8888 fourcc_code('A', 'R', '2', '4');
        // DRM_FORMAT_MOD_LINEAR fourcc_mod_code(NONE, 0)
        assert_eq!(Format::Argb8888.fourcc(), 0x3432_5241);
        assert_eq!(Modifier::Linear.value(), 0);
    }

    #[test]
    fn ids_order_by_set_then_index() {
        let a = BufferId {
            set: SetId(1),
            index: 2,
        };
        let b = BufferId {
            set: SetId(2),
            index: 0,
        };
        assert!(a < b);
        assert!(SetId(1) < SetId(2));
    }
}
