// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The GPU path of the UI plane (ADR-0012, points 2 and 3): the UI buffers lent to a front end
//! that renders with the GPU, as dma-bufs, and shown only once the GPU has finished them.
//!
//! - **Lending** ([`Display::gpu_lend`]): the same dumb buffers the CPU path draws into (the
//!   UI's size, ARGB8888, linear), each exported once (PRIME) and lent as a duplicate of that
//!   descriptor. While they are lent [`Display::ui_surface`] lends nothing: one front end draws
//!   at a time. [`Display::gpu_return`] gives them back to the CPU path.
//! - **Fences** ([`Display::gpu_submit`]): a submitted buffer waits ([`UiState::Fenced`]) until
//!   its fence has signalled and its target flip has come. Each commit's request looks at the
//!   fence with a zero-timeout poll (`Inner::gpu_promote`): a finished buffer joins that
//!   commit, an unfinished one waits for the next, and the frame on screen stays. The fence is
//!   never the commit's `IN_FENCE_FD`, so the commit that carries a video frame never waits on
//!   the UI; and the buffer's own dma-buf is polled the same way, as the kernel waits in the
//!   commit for the fences the GPU left on it (implicit sync, vc4's planes on the Pi 5 through
//!   `drm_gem_plane_helper_prepare_fb`) whatever fence the UI gave. A fence or buffer that
//!   polls an error or a hang-up is taken as done. A refused commit is made again without the
//!   UI's frame first (then without the subtitle), the frame blamed only when that went through.
//! - **Who commits:** while a file plays, the presenter's commits (one a refresh) carry the
//!   UI's frame; otherwise the front end's own calls do: [`Display::gpu_submit`] and
//!   [`Display::gpu_next`] make a non-blocking commit with a flip event, and `gpu_next` waits
//!   for the fence and the flip on the UI's thread, in slices, never in a hot loop. A target ahead
//!   of the next flip asks for vblank events until it comes; without a file playing the next
//!   flip's sequence is reckoned by time from the last event, so a frame after an idle gap is
//!   on time, and its lateness (for `Next`) is measured by time from its submission.
//! - **Flips** ([`FlipClock`]): every flip and vblank event of the CRTC counted into a sequence
//!   that never goes back: the kernel's count between modesets, the events' times across one
//!   (the count may start again with the CRTC).
//! - **Modes:** a mode set keeps the set (the buffers stay the UI's size, which the plane scales
//!   to the new mode in the modeset's own commit) and tells [`GpuEvent::Output`]; nothing here
//!   revokes a set. A set ends with the display, which the host tells the UI as revoked.
//!
//! Every new branch on the commit path is behind a lent set (`Inner::gpu`): without one the
//! requests, the commits and their timing are the CPU path's as before; only the flips are
//! counted.

use std::collections::VecDeque;
use std::os::fd::AsRawFd;

use super::*;

/// Events waiting for the UI at most (each submitted buffer gives a `Shown` and a `Released`,
/// three buffers, one `Output`): past it the oldest goes, said in the journal.
const MAX_EVENTS: usize = 64;

/// How long [`Display::gpu_next`] polls the DRM fd at a time while no file plays: another
/// thread (a modeset, a hot-plug) may read the event it waits for.
const POLL_SLICE: Duration = Duration::from_millis(10);

/// A buffer lent: its place in the set, its layout, and a dma-buf of it that is the caller's.
/// The format is ARGB8888 (premultiplied alpha), the layout linear, starting at offset 0.
#[derive(Debug)]
pub struct GpuBuffer {
    pub index: u32,
    pub width: u32,
    pub height: u32,
    /// Bytes from one row to the next.
    pub pitch: u32,
    pub fd: OwnedFd,
}

/// The UI buffers, all lent at once.
#[derive(Debug)]
pub struct GpuSet {
    /// The set's id on this display (one set a display: the buffers are kept through modes).
    pub set: u64,
    pub buffers: Vec<GpuBuffer>,
}

/// Why nothing was lent.
#[derive(Debug)]
pub enum GpuLendError {
    /// The display has no plane for the UI, or no buffer could be made.
    NoPlane,
    /// A CPU frame is being drawn into one of the buffers: try again shortly.
    Busy,
    /// A dma-buf of a buffer couldn't be made.
    Export(io::Error),
}

/// Why a submission was refused (its fence was closed; the buffer stays the UI's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuSubmitError {
    /// No set is lent.
    NotLent,
    /// An older set's.
    Revoked,
    /// No such buffer.
    Unknown,
    /// Submitted and not released yet, or a frame of the CPU path's still on screen.
    InUse,
}

/// The flip a submission is meant for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuTarget {
    /// The next flip.
    Next,
    /// The flip of this [`GpuFlip::sequence`]: never before it.
    Flip(u64),
}

/// A refresh of the display, from its flip or vblank event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpuFlip {
    /// One more each refresh (more when refreshes passed unseen); never back, modesets too.
    pub sequence: u64,
    /// The event's time, `CLOCK_MONOTONIC` microseconds.
    pub time_us: i64,
    /// The refresh period of the mode it was in, nanoseconds (0: unknown).
    pub period_ns: u64,
}

/// Why a lent buffer is the UI's again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuRelease {
    /// It was on screen (a newer frame or the plane's hiding took its place).
    OffScreen,
    /// Never shown: a newer submission took its place.
    Replaced,
    /// Never shown: the plane was taken off.
    Hidden,
    /// Never shown: the kernel refused its commit.
    Refused { errno: Option<i32> },
}

/// The output as a GPU front end draws for it.
#[derive(Clone, Debug, PartialEq)]
pub struct GpuOutput {
    pub mode: ModeTiming,
    /// The exact refresh period from the mode's timings, nanoseconds (0: unknown).
    pub period_ns: u64,
    pub transfer: UiTransfer,
}

/// What happened on the GPU path, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum GpuEvent {
    /// `index` went on screen at `flip`, `late_by` refreshes after its target.
    Shown {
        set: u64,
        index: u32,
        flip: GpuFlip,
        late_by: u64,
    },
    /// `index` is the UI's again.
    Released {
        set: u64,
        index: u32,
        why: GpuRelease,
    },
    /// The output changed (mode, refresh, curve); the set is kept.
    Output(GpuOutput),
    /// The video tap's news, while it is on ([`super::tap`]).
    Video(super::tap::TapNews),
}

/// The GPU path's counts on this display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GpuCounters {
    pub submitted: u64,
    pub shown: u64,
    /// Shown after their target.
    pub late: u64,
    /// Replaced unshown.
    pub replaced: u64,
    /// Their commit refused.
    pub refused: u64,
}

/// A set lent: its news for the UI.
pub(crate) struct Lent {
    events: VecDeque<GpuEvent>,
    /// A vblank request was refused (said once, until one is taken again).
    vblank_refused: bool,
}

/// What a flip's time may be off by (microsecond stamps, the vblank's timestamping): a frame
/// shown this much past a refresh after its submission is still on time.
const STAMP_SLACK_NS: u64 = 50_000;

/// What [`Inner::gpu_progress`] compares: the request outstanding (its tag), the frame
/// waiting and whether its fence is open, the last flip's sequence, the events waiting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Progress(Option<u64>, Option<(usize, bool)>, Option<u64>, usize);

/// A poll that returns sooner than this did not wait.
const QUICK: Duration = Duration::from_millis(1);

/// The exact refresh period of `mode` in nanoseconds; 0 when its timings don't say.
pub(crate) fn period_ns(mode: &ModeTiming) -> u64 {
    match mode.refresh() {
        Some((num, den)) if num > 0 => {
            ((u128::from(den) * 1_000_000_000 + u128::from(num) / 2) / u128::from(num)) as u64
        }
        _ => 0,
    }
}

/// The display's flips, counted: a sequence that never goes back.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FlipClock {
    last: Option<GpuFlip>,
    /// The kernel's count at the last event, while no modeset came since.
    kernel: Option<u32>,
    period_ns: u64,
}

/// More refreshes than this between two events of one mode: the kernel's count is not
/// believed (a wrapped or reset counter), the events' times are.
const MAX_KERNEL_STEP: u64 = 1 << 20;

impl FlipClock {
    pub(crate) fn new(period_ns: u64) -> FlipClock {
        FlipClock {
            last: None,
            kernel: None,
            period_ns,
        }
    }

    /// Refreshes between the last flip and `time_us` by the period: at least one.
    fn by_time(&self, last: &GpuFlip, time_us: i64) -> u64 {
        let dt_ns = (time_us.saturating_sub(last.time_us)).max(0) as u64 * 1000;
        match dt_ns.checked_add(self.period_ns / 2) {
            Some(n) if self.period_ns > 0 => (n / self.period_ns).max(1),
            _ => 1,
        }
    }

    /// A flip or vblank event: the kernel's count `kernel` at `time_us`. Events no later than
    /// the last are old news (a request given up on) and change nothing.
    pub(crate) fn saw(&mut self, kernel: u32, time_us: i64) {
        let sequence = match self.last {
            None => 1,
            Some(last) if time_us <= last.time_us => return,
            Some(last) => {
                let step = match self.kernel {
                    Some(k) => {
                        let d = u64::from(kernel.wrapping_sub(k));
                        if (1..=MAX_KERNEL_STEP).contains(&d) {
                            d
                        } else {
                            self.by_time(&last, time_us)
                        }
                    }
                    None => self.by_time(&last, time_us),
                };
                last.sequence + step
            }
        };
        self.kernel = Some(kernel);
        self.last = Some(GpuFlip {
            sequence,
            time_us,
            period_ns: self.period_ns,
        });
    }

    /// A flip whose event never came, taken as at `now_us` (by time: the kernel's count isn't
    /// known for it).
    pub(crate) fn assumed(&mut self, now_us: i64) {
        let sequence = match self.last {
            None => 1,
            Some(last) if now_us <= last.time_us => return,
            Some(last) => last.sequence + self.by_time(&last, now_us),
        };
        self.kernel = None;
        self.last = Some(GpuFlip {
            sequence,
            time_us: now_us,
            period_ns: self.period_ns,
        });
    }

    /// A modeset: the count may start again; the period is the new mode's.
    pub(crate) fn modeset(&mut self, period_ns: u64) {
        self.kernel = None;
        self.period_ns = period_ns;
    }

    pub(crate) fn last(&self) -> Option<GpuFlip> {
        self.last
    }

    /// The sequence the next flip will have (a commit made now shows then), from the last
    /// event: right while events come each refresh (a file playing).
    pub(crate) fn next_sequence(&self) -> u64 {
        self.last.map_or(1, |f| f.sequence + 1)
    }

    /// The sequence of the last refresh at `now_us`, by the period from the last event (no
    /// event needed: the display refreshes whether or not anything is committed); none
    /// before the first event.
    pub(crate) fn sequence_at(&self, now_us: i64) -> Option<u64> {
        let last = self.last?;
        if self.period_ns == 0 || now_us <= last.time_us {
            return Some(last.sequence);
        }
        let dt_ns = (now_us - last.time_us) as u64 * 1000;
        Some(last.sequence + dt_ns / self.period_ns)
    }
}

impl Inner {
    /// Tells the UI, while a set is lent.
    pub(super) fn gpu_push(&mut self, event: GpuEvent) {
        let Some(lent) = self.gpu.as_mut() else {
            return;
        };
        if matches!(event, GpuEvent::Output(_)) {
            // only the latest output matters
            lent.events.retain(|e| !matches!(e, GpuEvent::Output(_)));
        }
        if matches!(event, GpuEvent::Video(super::tap::TapNews::Picture { .. })) {
            // one comes at every flip: only the latest matters, and a UI that stalls must
            // not lose a `Revoked` to a queue full of them
            lent.events
                .retain(|e| !matches!(e, GpuEvent::Video(super::tap::TapNews::Picture { .. })));
        }
        if lent.events.len() >= MAX_EVENTS {
            log!("GPU path: the UI reads no events; the oldest is dropped");
            lent.events.pop_front();
        }
        lent.events.push_back(event);
        self.gpu_wake.notify_all();
    }

    /// The sequence the next flip will have: from the presenter's events while a file plays
    /// (one a refresh), else estimated by time from the last one (after an idle gap the last
    /// event is long past).
    fn gpu_next_flip(&self) -> u64 {
        if self.driven {
            return self.flips.next_sequence();
        }
        self.flips
            .sequence_at(self.dev.now_us())
            .map_or(1, |seq| seq + 1)
    }

    /// Slot `i` is the UI's again, for `why` (nothing while no set is lent).
    pub(super) fn gpu_release(&mut self, i: usize, why: GpuRelease) {
        let submitted = self.ui.get_mut(i).is_some_and(|s| {
            s.fence = None;
            s.next_since = None;
            s.target.take().is_some()
        });
        if self.gpu.is_none() {
            return;
        }
        // told for a frame of the CPU path's too (the UI's from now on), counted only for the
        // GPU's own
        match why {
            GpuRelease::Replaced if submitted => self.gpu_counters.replaced += 1,
            GpuRelease::Refused { .. } if submitted => self.gpu_counters.refused += 1,
            GpuRelease::Replaced
            | GpuRelease::Refused { .. }
            | GpuRelease::OffScreen
            | GpuRelease::Hidden => {}
        }
        let set = self.ui_set;
        self.gpu_push(GpuEvent::Released {
            set,
            index: i as u32,
            why,
        });
    }

    /// Slot `i` went on screen at the last flip: told when it was a GPU submission.
    pub(super) fn gpu_shown(&mut self, i: usize) {
        if self.gpu.is_none() {
            return;
        }
        let Some((target, since)) = self.ui.get(i).and_then(|s| Some((s.target?, s.next_since)))
        else {
            return;
        };
        let flip = self.flips.last().unwrap_or(GpuFlip {
            sequence: target,
            time_us: self.dev.now_us(),
            period_ns: self.flips.period_ns,
        });
        let late_by = match since {
            // meant for the first flip after its submission: refreshes after that one, by time
            // (an estimate of the flip count after an idle gap may be off by the clock's drift)
            Some(t0) if flip.period_ns > 0 => {
                let dt_ns = flip.time_us.saturating_sub(t0).max(0) as u64 * 1000;
                dt_ns
                    .saturating_sub(STAMP_SLACK_NS)
                    .div_ceil(flip.period_ns)
                    .saturating_sub(1)
            }
            _ => flip.sequence.saturating_sub(target),
        };
        self.gpu_counters.shown += 1;
        if late_by > 0 {
            self.gpu_counters.late += 1;
        }
        let set = self.ui_set;
        self.gpu_push(GpuEvent::Shown {
            set,
            index: i as u32,
            flip,
            late_by,
        });
    }

    /// The output changed: told to a GPU front end.
    pub(super) fn gpu_output_changed(&mut self) {
        if self.gpu.is_some() {
            let out = self.gpu_output_now();
            self.gpu_push(GpuEvent::Output(out));
        }
    }

    fn gpu_output_now(&self) -> GpuOutput {
        GpuOutput {
            mode: self.output.mode.clone(),
            period_ns: period_ns(&self.output.mode),
            transfer: match self.output.dynamic {
                Dynamic::Sdr => UiTransfer::Sdr,
                Dynamic::Hdr10 => UiTransfer::Pq,
                Dynamic::Hlg => UiTransfer::Hlg,
            },
        }
    }

    /// A GPU submission whose fence has signalled (a zero-timeout poll, never a wait) and
    /// whose target the next flip reaches becomes the UI plane's next change. Nothing while
    /// no set is lent.
    pub(super) fn gpu_promote(&mut self) {
        if self.gpu.is_none() {
            return;
        }
        let next = self.gpu_next_flip();
        let Some(i) = self.ui.iter().position(|s| s.state == UiState::Fenced) else {
            return;
        };
        let s = &mut self.ui[i];
        if s.target.is_some_and(|t| t > next) {
            return;
        }
        if let Some(fence) = s.fence.as_ref() {
            if !done(fence) {
                return;
            }
            // signalled: the fence is closed now
            s.fence = None;
        }
        // and the buffer itself: the kernel waits, in the commit, for the fences the GPU left
        // on it (implicit sync), whatever fence the UI gave; while any is unsignalled the
        // frame stays out, so the commit that carries the video never waits on the UI
        if let Some(buf) = s.export.as_ref()
            && !done(buf)
        {
            return;
        }
        s.state = UiState::Pending;
        self.ui_change = Some(Some(i));
    }

    /// A frame waiting for a target the next flip doesn't reach yet.
    fn gpu_waits_for_target(&self) -> bool {
        let next = self.gpu_next_flip();
        self.ui
            .iter()
            .any(|s| s.state == UiState::Fenced && s.target.is_some_and(|t| t > next))
    }

    /// What says, without the lock, that a waiting frame may have come of age: its fence, or
    /// its buffer's own (a duplicate, to poll without the lock); none while it waits for its
    /// target, which a vblank event or the time brings.
    fn gpu_wait_fd(&self) -> Option<OwnedFd> {
        if self.gpu_waits_for_target() {
            return None;
        }
        let s = self.ui.iter().find(|s| s.state == UiState::Fenced)?;
        s.fence.as_ref().or(s.export.as_ref())?.try_clone().ok()
    }

    /// What tells a waiting pass from one that made progress: the request outstanding, the
    /// frame waiting and whether its fence is still open, the last flip, the events.
    fn gpu_progress(&self) -> Progress {
        Progress(
            self.flip.map(|p| p.tag),
            self.ui
                .iter()
                .position(|s| s.state == UiState::Fenced)
                .map(|i| (i, self.ui[i].fence.is_some())),
            self.flips.last().map(|f| f.sequence),
            self.gpu.as_ref().map_or(0, |l| l.events.len()),
        )
    }

    /// A commit refused (not `EBUSY`) that carried a GPU frame: the frame is left out, for
    /// the commit to be made again without it, then [`Inner::blame_gpu_frame`] with the
    /// retry's result. The frame left out and the refusal's errno, when to retry.
    pub(super) fn leave_out_gpu_frame(
        &mut self,
        result: &Result<(), DisplayError>,
    ) -> Option<(usize, Option<i32>)> {
        let Err(DisplayError::Rejected(_, e)) = result else {
            return None;
        };
        if self.gpu.is_none() || e.raw_os_error() == Some(libc::EBUSY) {
            return None;
        }
        let Some(Some(i)) = self.ui_change else {
            return None;
        };
        if self.ui.get(i).is_none_or(|s| s.state != UiState::Pending) {
            return None;
        }
        self.ui_change = None;
        self.plane_color = None;
        Some((i, e.raw_os_error()))
    }

    /// The commit went through without the GPU frame left out: it was to blame, and is given
    /// back ([`GpuRelease::Refused`]). Refused without it too: the refusal was another's, and
    /// the frame waits for the next commit again.
    pub(super) fn blame_gpu_frame(
        &mut self,
        (i, errno): (usize, Option<i32>),
        retry: &Result<(), DisplayError>,
    ) {
        if retry.is_ok() {
            self.gpu_refused(i, errno);
        } else if self.ui.get(i).is_some_and(|s| s.state == UiState::Pending) {
            self.ui_change = Some(Some(i));
        }
    }

    fn gpu_refused(&mut self, i: usize, errno: Option<i32>) {
        log!(
            "GPU path: the kernel refused the UI's frame (errno {errno:?}); the one on screen stays"
        );
        if let Some(s) = self.ui.get_mut(i) {
            s.state = UiState::Free;
        }
        self.ui_change = None;
        self.gpu_release(i, GpuRelease::Refused { errno });
    }

    /// While no file plays, the front end's calls make the commits: the events there are
    /// read, and a frame ready goes out in a non-blocking commit with a flip event (one at a
    /// time); a target ahead asks for a vblank event. Never waits.
    fn gpu_pump(&mut self, real_fd: bool) {
        if self.driven || self.gpu.is_none() {
            return;
        }
        self.drain(real_fd);
        self.give_up_stale();
        if self.flip.is_some() {
            return;
        }
        let mut req = Vec::new();
        self.ui_props_if_changed(&mut req);
        if req.is_empty() {
            // a frame meant for a later flip: a vblank event at each refresh until it comes
            // (refused, the time brings it: `gpu_next_flip`)
            if self.gpu_waits_for_target() {
                let result = self.idle_vblank();
                if let Some(lent) = self.gpu.as_mut() {
                    match result {
                        Ok(()) => lent.vblank_refused = false,
                        Err(e) if !lent.vblank_refused => {
                            lent.vblank_refused = true;
                            log!("GPU path: {e}; the frame's flip is counted by time");
                        }
                        Err(_) => {}
                    }
                }
            }
            return;
        }
        let tag = self.new_tag();
        match self.commit(&req, ATOMIC_NONBLOCK | PAGE_FLIP_EVENT, "UI", tag) {
            Ok(()) => {
                self.flip = Some(Pending {
                    flip: true,
                    new_frame: false,
                    since: Instant::now(),
                    tag,
                });
                self.ui_committed();
            }
            // a flip still pending in the kernel: the next pass
            Err(DisplayError::Rejected(_, e)) if e.raw_os_error() == Some(libc::EBUSY) => {}
            // a GPU frame refused is given back; a hide refused is tried again next pass
            Err(DisplayError::Rejected(_, e)) => {
                if let Some(Some(i)) = self.ui_change
                    && self.ui.get(i).is_some_and(|s| s.state == UiState::Pending)
                {
                    self.gpu_refused(i, e.raw_os_error());
                }
            }
            Err(e) => log!("GPU path: {e}"),
        }
    }
}

/// Whether a fence or a dma-buf is done (a zero-timeout poll, never a wait): readable, or
/// never to be (an error or a hang-up on it: not a fence that can be waited on; shown rather
/// than kept back for good).
fn done(fd: &OwnedFd) -> bool {
    match sys::poll_any_ready(&[fd.as_raw_fd()], Duration::ZERO) {
        Ok(ready) => ready,
        Err(e) => {
            log!("GPU path: polling a fence failed ({e}); taken as signalled");
            true
        }
    }
}

impl Display {
    /// Lends the UI buffers to a GPU front end, each as a dma-buf of the caller's own (made
    /// now, the first time). Called again while lent, the same buffers with new descriptors,
    /// their states unchanged. From now until [`Display::gpu_return`] the CPU path lends no
    /// buffer ([`Display::ui_surface`] is none). A buffer the CPU path left on screen, or
    /// about to go on it, is the core's until its [`GpuEvent::Released`].
    pub fn gpu_lend(&self) -> Result<GpuSet, GpuLendError> {
        let mut g = self.lock();
        if g.ui_plane.is_none() {
            return Err(GpuLendError::NoPlane);
        }
        g.ensure_ui_buffers();
        if g.ui.is_empty() {
            return Err(GpuLendError::NoPlane);
        }
        if g.gpu.is_none() && g.ui.iter().any(|s| s.state == UiState::Lent) {
            return Err(GpuLendError::Busy);
        }
        let mut buffers = Vec::with_capacity(g.ui.len());
        for (i, s) in g.ui.iter_mut().enumerate() {
            let Some(buf) = s.buf.as_ref() else {
                return Err(GpuLendError::Busy);
            };
            if s.export.is_none() {
                let fd = buf.export().map_err(GpuLendError::Export)?;
                s.export = Some(fd);
            }
            let fd = match s.export.as_ref().map(|f| f.try_clone()) {
                Some(Ok(fd)) => fd,
                Some(Err(e)) => return Err(GpuLendError::Export(e)),
                None => return Err(GpuLendError::Export(io::Error::other("no dma-buf"))),
            };
            buffers.push(GpuBuffer {
                index: i as u32,
                width: s.width,
                height: s.height,
                pitch: buf.stride(),
                fd,
            });
        }
        if g.gpu.is_none() {
            g.gpu = Some(Lent {
                events: VecDeque::new(),
                vblank_refused: false,
            });
            if let Some(b) = buffers.first() {
                log!(
                    "GPU path: {} UI buffers lent ({}x{} ARGB8888 linear, pitch {}), set {}",
                    buffers.len(),
                    b.width,
                    b.height,
                    b.pitch,
                    g.ui_set
                );
            }
        }
        Ok(GpuSet {
            set: g.ui_set,
            buffers,
        })
    }

    /// Takes a rendered buffer back, to be shown with the first commit after its fence has
    /// signalled and its target has come (the module's comment). A submission still waiting
    /// (for its fence, or for its commit) is replaced by this one ([`GpuRelease::Replaced`]).
    /// The fence is the display's from the call, also when it is refused (then closed). Never
    /// waits: while no file plays, a buffer ready goes out in a non-blocking commit now.
    pub fn gpu_submit(
        &self,
        set: u64,
        index: u32,
        fence: Option<OwnedFd>,
        target: GpuTarget,
    ) -> Result<(), GpuSubmitError> {
        let mut g = self.lock();
        if g.gpu.is_none() {
            return Err(GpuSubmitError::NotLent);
        }
        if set < g.ui_set {
            return Err(GpuSubmitError::Revoked);
        }
        let i = index as usize;
        if set != g.ui_set || i >= g.ui.len() {
            return Err(GpuSubmitError::Unknown);
        }
        if g.ui[i].state != UiState::Free {
            return Err(GpuSubmitError::InUse);
        }
        for j in 0..g.ui.len() {
            if j != i && matches!(g.ui[j].state, UiState::Fenced | UiState::Pending) {
                g.ui[j].state = UiState::Free;
                if g.ui_change == Some(Some(j)) {
                    g.ui_change = None;
                }
                g.gpu_release(j, GpuRelease::Replaced);
            }
        }
        let (target, next_since) = match target {
            GpuTarget::Next => (g.gpu_next_flip(), Some(g.dev.now_us())),
            GpuTarget::Flip(sequence) => (sequence, None),
        };
        let s = &mut g.ui[i];
        s.state = UiState::Fenced;
        s.fence = fence;
        s.target = Some(target);
        s.next_since = next_since;
        g.gpu_counters.submitted += 1;
        g.gpu_pump(self.event_fd.is_some());
        Ok(())
    }

    /// The GPU path's next event, waiting up to `timeout` (none: until one comes); none when
    /// nothing came in time, or no set is lent (after waiting). While no file plays it makes
    /// the commits itself (as [`Display::gpu_submit`]) and waits on the fence and the flip;
    /// while one plays it waits for the presenter's news. Never holds the display's lock while
    /// it waits.
    pub fn gpu_next(&self, timeout: Option<Duration>) -> Option<GpuEvent> {
        let deadline = timeout.map(|t| Instant::now() + t);
        let wake = self.lock().gpu_wake.clone();
        let mut g = self.lock();
        // the state before a poll that returned at once: unchanged after it, no hot loop
        let mut quick: Option<_> = None;
        loop {
            g.gpu_pump(self.event_fd.is_some());
            if let Some(e) = g.gpu.as_mut().and_then(|l| l.events.pop_front()) {
                return Some(e);
            }
            let left = match deadline {
                Some(d) => d.saturating_duration_since(Instant::now()),
                None => Duration::from_secs(3600),
            };
            if left.is_zero() {
                return None;
            }
            let slice = left.min(POLL_SLICE);
            if g.gpu.is_some() && !g.driven {
                let now = g.gpu_progress();
                if quick.take() == Some(now) {
                    // nothing came of a poll that didn't wait: the condvar's slice instead
                    g = wake
                        .wait_timeout(g, slice)
                        .unwrap_or_else(|p| p.into_inner())
                        .0;
                    continue;
                }
                let drm = g.flip.is_some();
                let waiting = if drm { None } else { g.gpu_wait_fd() };
                let mut fds = Vec::with_capacity(2);
                match self.event_fd {
                    Some(fd) if drm => fds.push(fd),
                    // the fake device: its clock moves to the event
                    None if drm => {
                        let sleep = g.dev.idle_wait(left);
                        if !sleep.is_zero() {
                            drop(g);
                            std::thread::sleep(sleep);
                            g = self.lock();
                        }
                        continue;
                    }
                    Some(_) | None => {}
                }
                if let Some(f) = waiting.as_ref() {
                    fds.push(f.as_raw_fd());
                }
                if !fds.is_empty() {
                    drop(g);
                    let started = Instant::now();
                    if let Err(e) = sys::poll_any_ready(&fds, slice) {
                        log!("GPU path: poll: {e}");
                        std::thread::sleep(slice);
                    }
                    if started.elapsed() < QUICK {
                        quick = Some(now);
                    }
                    g = self.lock();
                    continue;
                }
                if g.gpu_waits_for_target() {
                    // no vblank event coming: the time brings the target
                    g = wake
                        .wait_timeout(g, slice)
                        .unwrap_or_else(|p| p.into_inner())
                        .0;
                    continue;
                }
            }
            // the presenter's news (or a change of who commits, or the set's return)
            g = wake
                .wait_timeout(g, left)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }

    /// Gives the lent buffers back to the CPU path (the GPU front end is gone): a submission
    /// waiting is dropped, its fence closed; the frame on screen stays until the CPU path
    /// replaces it. The UI's own descriptors of the buffers are its own to close.
    pub fn gpu_return(&self) {
        let mut g = self.lock();
        // the tap goes with the set: its holds let go, untold (no one to tell)
        g.tap_off(false);
        if g.gpu.take().is_none() {
            return;
        }
        for i in 0..g.ui.len() {
            let s = &mut g.ui[i];
            s.fence = None;
            s.target = None;
            s.next_since = None;
            if matches!(s.state, UiState::Fenced | UiState::Pending) {
                s.state = UiState::Free;
                if g.ui_change == Some(Some(i)) {
                    g.ui_change = None;
                }
            }
        }
        let c = g.gpu_counters;
        log!(
            "GPU path: the UI buffers are back with the CPU path ({} submitted, {} shown, {} late, {} replaced, {} refused)",
            c.submitted,
            c.shown,
            c.late,
            c.replaced,
            c.refused
        );
        g.gpu_wake.notify_all();
    }

    /// Whether a GPU front end has the UI buffers.
    pub fn gpu_lent(&self) -> bool {
        self.lock().gpu.is_some()
    }

    /// The output as a GPU front end draws for it.
    pub fn gpu_output(&self) -> GpuOutput {
        self.lock().gpu_output_now()
    }

    /// The display's last flip or vblank, whether or not the UI's frame changed at it.
    pub fn gpu_last_flip(&self) -> Option<GpuFlip> {
        self.lock().flips.last()
    }

    /// The GPU path's counts on this display.
    pub fn gpu_counters(&self) -> GpuCounters {
        self.lock().gpu_counters
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flip(c: &FlipClock) -> (u64, i64) {
        let f = c.last().expect("a flip");
        (f.sequence, f.time_us)
    }

    #[test]
    fn the_flip_count_follows_the_kernel_between_modesets() {
        let mut c = FlipClock::new(16_666_667);
        assert_eq!(c.next_sequence(), 1);
        c.saw(5000, 1_000_000);
        assert_eq!(flip(&c), (1, 1_000_000));
        c.saw(5001, 1_016_667);
        assert_eq!(flip(&c).0, 2);
        // three refreshes unseen: the kernel's count says so
        c.saw(5004, 1_066_667);
        assert_eq!(flip(&c).0, 5);
        // an old event (a request given up on) changes nothing
        c.saw(5003, 1_050_000);
        assert_eq!(flip(&c).0, 5);
        // the 32-bit count wraps
        let mut w = FlipClock::new(16_666_667);
        w.saw(u32::MAX, 1_000_000);
        w.saw(0, 1_016_667);
        assert_eq!(flip(&w).0, 2);
    }

    #[test]
    fn across_a_modeset_the_count_goes_on_by_time() {
        let mut c = FlipClock::new(16_666_667);
        c.saw(9000, 1_000_000);
        c.saw(9001, 1_016_667);
        // the CRTC set again at 24000/1001 Hz: its count starts from 0, 250 ms later
        c.modeset(41_708_333);
        c.saw(0, 1_266_667);
        let (seq, _) = flip(&c);
        assert_eq!(seq, 2 + 6, "250 ms at 41.7 ms a refresh");
        assert_eq!(c.last().map(|f| f.period_ns), Some(41_708_333));
        c.saw(1, 1_308_375);
        assert_eq!(flip(&c).0, seq + 1);
        // a flip given up on is counted by time, and the count after it too
        c.assumed(1_391_791);
        assert_eq!(flip(&c).0, seq + 3);
        c.saw(4, 1_433_500);
        assert_eq!(flip(&c).0, seq + 4);
    }

    #[test]
    fn the_period_is_the_mode_s_exact_one() {
        let m = ModeTiming {
            clock_khz: 296_703,
            htotal: 5500,
            vtotal: 2250,
            ..Default::default()
        };
        // 5500 * 2250 / 296.703 MHz: 41.708375 ms (24000/1001 Hz within the clock's kHz)
        assert_eq!(period_ns(&m), 41_708_375);
        assert_eq!(period_ns(&ModeTiming::default()), 0);
    }
}
