// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A fake display and its UI plane, for a GPU front end's tests on a machine with no display
//! and no GPU: [`FakeDisplay`] is the test's side (its clock, its modes, its fences),
//! [`FakePlane`] the UI's (a [`Plane`] whose [`Plane::gpu`] is the [`GpuPlane`] path), the
//! two sharing one state.
//!
//! It keeps the contract of [`crate::plane::gpu`]: three buffers lent at once; a buffer
//! submitted is the core's until it is released, and refused `InUse` until then; a revoked
//! set's buffers are refused `Revoked`; a submission waits for its target and its fence, and
//! a newer one replaces it; the display flips once a refresh on its own clock, and each flip
//! that changes the plane is told in order (the new frame shown, then the old one released).
//!
//! What it doesn't model: the buffers' memory. Their descriptors are real (each the read end
//! of a pipe of its own, so a UI can hold, duplicate and close them as it would a dma-buf) but
//! hold no pixels, and the fences' descriptors are only taken and closed: whether a fence has
//! signalled is the test's to say ([`FakeDisplay::set_fence_delay`],
//! [`FakeDisplay::signal_fences`]). A commit and its flip are one moment, the refresh.
//!
//! The clock moves only when the test says ([`FakeDisplay::advance`]); [`GpuPlane::next`]
//! waits in real time for what another thread's test does.

use std::collections::VecDeque;
use std::os::fd::OwnedFd;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use crate::display::Mode;
use crate::plane::gpu::{
    BufferId, BufferInfo, BufferSet, Flip, Format, GpuCounters, GpuEvent, GpuPlane, LentBuffer,
    Modifier, Output, Release, Revoke, SetId, Submit, SubmitError, Target,
};
use crate::plane::{Frame, Plane, PlaneError, PlaneInfo, Presented, Transfer};

/// The UI plane's size on the box (`TERN_UI_SIZE`'s default).
pub const UI_SIZE: (u32, u32) = (1920, 1080);
/// Buffers in a set, as the core makes them (ADR-0012, point 2).
pub const BUFFERS: u32 = 3;
/// Where the fake clock starts.
pub const START: Duration = Duration::from_secs(1);

/// An output for `mode` and `transfer`, its period from the mode's rate as the settings round
/// it (23.976 Hz is 41 708 375 ns, not 1001/24 000 s): what the real core reads from the mode's
/// timings is exact.
pub fn output(mode: Mode, transfer: Transfer) -> Output {
    let period = 1_000_000_000_000u64
        .checked_div(u64::from(mode.millihertz))
        .unwrap_or(0);
    Output {
        mode,
        period: Duration::from_nanos(period),
        transfer,
    }
}

/// A descriptor to stand in for a GPU fence in a UI's tests (a pipe's read end): the fake
/// takes and closes it, whatever it is.
pub fn fence() -> std::io::Result<OwnedFd> {
    let (read, _write) = std::io::pipe()?;
    Ok(OwnedFd::from(read))
}

/// A submission waiting for its flip.
#[derive(Clone, Copy, Debug)]
struct Waiting {
    buffer: BufferId,
    /// The sequence it is meant for.
    target: u64,
    /// When its fence signals; none: not until the test says.
    ready_at: Option<Duration>,
}

#[derive(Debug)]
struct State {
    width: u32,
    height: u32,
    open: bool,
    output: Output,
    /// The current set, and whether it was lent.
    set: SetId,
    lent: bool,
    now: Duration,
    next_flip: Duration,
    /// The count of refreshes so far.
    sequence: u64,
    last_flip: Option<Flip>,
    waiting: Option<Waiting>,
    on_screen: Option<BufferId>,
    /// The plane goes off at the next flip.
    hiding: bool,
    events: VecDeque<GpuEvent>,
    counters: GpuCounters,
    fence_delay: Option<Duration>,
    refuse: Option<Option<i32>>,
    /// Frames drawn on the CPU path, and its one buffer.
    cpu_frames: u64,
    cpu: Vec<u8>,
}

impl State {
    fn push(&mut self, event: GpuEvent) {
        if let GpuEvent::Output(_) = event {
            self.events.retain(|e| !matches!(e, GpuEvent::Output(_)));
        }
        self.events.push_back(event);
    }

    /// The current set ends: told when it was lent; its buffers are no one's.
    fn revoke(&mut self, why: Revoke) {
        if self.lent {
            let set = self.set;
            self.push(GpuEvent::Revoked { set, why });
        }
        self.set = SetId(self.set.0 + 1);
        self.lent = false;
        self.waiting = None;
        self.on_screen = None;
        self.hiding = false;
    }

    /// The refresh at `self.now`.
    fn flip(&mut self) {
        self.sequence += 1;
        let flip = Flip {
            sequence: self.sequence,
            at: self.now,
            period: self.output.period,
        };
        self.last_flip = Some(flip);
        let due = self
            .waiting
            .filter(|w| w.target <= flip.sequence && w.ready_at.is_some_and(|r| r <= flip.at));
        if let Some(w) = due {
            self.waiting = None;
            if let Some(errno) = self.refuse.take() {
                self.counters.refused += 1;
                self.push(GpuEvent::Released {
                    buffer: w.buffer,
                    why: Release::Refused { errno },
                });
                return;
            }
            let late_by = flip.sequence - w.target;
            self.counters.shown += 1;
            if late_by > 0 {
                self.counters.late += 1;
            }
            self.push(GpuEvent::Shown {
                buffer: w.buffer,
                flip,
                late_by,
            });
            if let Some(old) = self.on_screen.replace(w.buffer) {
                self.push(GpuEvent::Released {
                    buffer: old,
                    why: Release::OffScreen,
                });
            }
        } else if self.hiding {
            self.hiding = false;
            if let Some(old) = self.on_screen.take() {
                self.push(GpuEvent::Released {
                    buffer: old,
                    why: Release::OffScreen,
                });
            }
        }
    }
}

struct Shared {
    state: Mutex<State>,
    /// The plane's reader waits on it for an event.
    events: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // nothing panics with the lock held; if a thread did, take the state as it is
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Changes the state and wakes a reader waiting for events.
    fn change<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        let out = f(&mut self.lock());
        self.events.notify_all();
        out
    }
}

/// The test's side of the fake display: see the module's comment.
#[derive(Clone)]
pub struct FakeDisplay {
    shared: Arc<Shared>,
}

impl FakeDisplay {
    /// A display open in `output`, its plane [`UI_SIZE`], its clock at [`START`], its first
    /// flip a period later; fences signal at once.
    pub fn new(output: Output) -> FakeDisplay {
        let state = State {
            width: UI_SIZE.0,
            height: UI_SIZE.1,
            open: true,
            output,
            set: SetId(1),
            lent: false,
            now: START,
            next_flip: START + output.period,
            sequence: 0,
            last_flip: None,
            waiting: None,
            on_screen: None,
            hiding: false,
            events: VecDeque::new(),
            counters: GpuCounters::default(),
            fence_delay: Some(Duration::ZERO),
            refuse: None,
            cpu_frames: 0,
            cpu: Vec::new(),
        };
        FakeDisplay {
            shared: Arc::new(Shared {
                state: Mutex::new(state),
                events: Condvar::new(),
            }),
        }
    }

    /// A handle on the UI's plane, to give the front end.
    pub fn plane(&self) -> FakePlane {
        FakePlane {
            shared: self.shared.clone(),
        }
    }

    /// The clock now.
    pub fn now(&self) -> Duration {
        self.shared.lock().now
    }

    /// The clock moves on by `dt`, the display flipping at each refresh it passes (none while
    /// closed). The flips it made.
    pub fn advance(&self, dt: Duration) -> u64 {
        self.shared.change(|s| {
            let end = s.now + dt;
            let mut flips = 0;
            while s.open && !s.output.period.is_zero() && s.next_flip <= end {
                s.now = s.next_flip;
                s.flip();
                s.next_flip += s.output.period;
                flips += 1;
            }
            s.now = end;
            flips
        })
    }

    /// The display sets another mode: the set is revoked ([`Revoke::Mode`], told if it was
    /// lent), then the new output told; the flips go on a period after now, their count
    /// unbroken.
    pub fn set_mode(&self, output: Output) {
        self.shared.change(|s| {
            s.revoke(Revoke::Mode);
            s.output = output;
            s.next_flip = s.now + output.period;
            s.push(GpuEvent::Output(output));
        });
    }

    /// The output's curve changes in the same mode (an HDR file starts): told, the buffers
    /// kept.
    pub fn set_transfer(&self, transfer: Transfer) {
        self.shared.change(|s| {
            s.output.transfer = transfer;
            let output = s.output;
            s.push(GpuEvent::Output(output));
        });
    }

    /// The display closes: the set is revoked ([`Revoke::Closed`]); nothing is lent or flips
    /// until [`FakeDisplay::open`].
    pub fn close(&self) {
        self.shared.change(|s| {
            s.revoke(Revoke::Closed);
            s.open = false;
        });
    }

    /// The display opens again in its output (told), a new set to lend.
    pub fn open(&self) {
        self.shared.change(|s| {
            if s.open {
                return;
            }
            s.open = true;
            s.next_flip = s.now + s.output.period;
            let output = s.output;
            s.push(GpuEvent::Output(output));
        });
    }

    /// When a submitted fence signals: `delay` after its submission on the fake clock, or
    /// never until [`FakeDisplay::signal_fences`] (none). A submission with no fence is ready
    /// at once.
    pub fn set_fence_delay(&self, delay: Option<Duration>) {
        self.shared.lock().fence_delay = delay;
    }

    /// Every fence waiting signals now.
    pub fn signal_fences(&self) {
        self.shared.change(|s| {
            let now = s.now;
            if let Some(w) = s.waiting.as_mut() {
                w.ready_at = Some(w.ready_at.map_or(now, |r| r.min(now)));
            }
        });
    }

    /// The next commit that would show a UI frame is refused, with `errno`.
    pub fn refuse_next_commit(&self, errno: Option<i32>) {
        self.shared.lock().refuse = Some(errno);
    }

    /// The buffer on screen.
    pub fn on_screen(&self) -> Option<BufferId> {
        self.shared.lock().on_screen
    }

    /// The buffer waiting for its flip.
    pub fn waiting(&self) -> Option<BufferId> {
        self.shared.lock().waiting.map(|w| w.buffer)
    }

    /// The current set's id (lent or not).
    pub fn set(&self) -> SetId {
        self.shared.lock().set
    }

    /// Events not read yet by the UI.
    pub fn unread(&self) -> usize {
        self.shared.lock().events.len()
    }

    /// Frames given on the CPU path ([`Plane::present`]) and shown.
    pub fn cpu_frames(&self) -> u64 {
        self.shared.lock().cpu_frames
    }
}

/// The UI's side of the fake display: a [`Plane`] with its [`GpuPlane`] path.
pub struct FakePlane {
    shared: Arc<Shared>,
}

/// A descriptor for a lent buffer: a pipe's read end, its write end closed.
fn descriptor() -> Result<OwnedFd, PlaneError> {
    let (read, _write) = std::io::pipe().map_err(|e| PlaneError::Failed {
        errno: e.raw_os_error(),
    })?;
    Ok(OwnedFd::from(read))
}

impl GpuPlane for FakePlane {
    fn lend(&mut self) -> Result<BufferSet, PlaneError> {
        let (set, width, height) = {
            let s = self.shared.lock();
            if !s.open {
                return Err(PlaneError::NotReady);
            }
            (s.set, s.width, s.height)
        };
        let buffers = (0..BUFFERS)
            .map(|index| {
                Ok(LentBuffer {
                    info: BufferInfo {
                        id: BufferId { set, index },
                        width,
                        height,
                        format: Format::Argb8888,
                        modifier: Modifier::Linear,
                        offset: 0,
                        pitch: width * 4,
                    },
                    fd: descriptor()?,
                })
            })
            .collect::<Result<Vec<_>, PlaneError>>()?;
        let mut s = self.shared.lock();
        if s.set != set || !s.open {
            // revoked meanwhile (another thread's test): what was made is dropped
            return Err(PlaneError::NotReady);
        }
        s.lent = true;
        Ok(BufferSet { set, buffers })
    }

    fn submit(&mut self, submit: Submit) -> Result<(), SubmitError> {
        let Submit {
            buffer,
            fence,
            target,
        } = submit;
        // the fence is the core's from here: closed now, as the fake can't wait on it
        let fenced = fence.is_some();
        drop(fence);
        self.shared.change(|s| {
            if !s.open {
                return Err(SubmitError::NotReady);
            }
            if buffer.set < s.set {
                return Err(SubmitError::Revoked);
            }
            if buffer.set != s.set || !s.lent || buffer.index >= BUFFERS {
                return Err(SubmitError::Unknown);
            }
            if s.on_screen == Some(buffer) || s.waiting.is_some_and(|w| w.buffer == buffer) {
                return Err(SubmitError::InUse);
            }
            let ready_at = if fenced {
                s.fence_delay.map(|d| s.now + d)
            } else {
                Some(s.now)
            };
            let target = match target {
                Target::Next => s.sequence + 1,
                Target::Flip { sequence } => sequence,
            };
            let new = Waiting {
                buffer,
                target,
                ready_at,
            };
            if let Some(old) = s.waiting.replace(new) {
                s.counters.replaced += 1;
                s.push(GpuEvent::Released {
                    buffer: old.buffer,
                    why: Release::Replaced,
                });
            }
            s.hiding = false;
            s.counters.submitted += 1;
            Ok(())
        })
    }

    fn next(&mut self, timeout: Option<Duration>) -> Option<GpuEvent> {
        let state = self.shared.lock();
        let empty = |s: &mut State| s.events.is_empty();
        let mut state = match timeout {
            Some(t) => {
                self.shared
                    .events
                    .wait_timeout_while(state, t, empty)
                    .unwrap_or_else(|p| p.into_inner())
                    .0
            }
            None => self
                .shared
                .events
                .wait_while(state, empty)
                .unwrap_or_else(|p| p.into_inner()),
        };
        state.events.pop_front()
    }

    fn output(&self) -> Option<Output> {
        let s = self.shared.lock();
        s.open.then_some(s.output)
    }

    fn last_flip(&self) -> Option<Flip> {
        self.shared.lock().last_flip
    }

    fn counters(&self) -> GpuCounters {
        self.shared.lock().counters
    }
}

impl Plane for FakePlane {
    fn info(&self) -> Option<PlaneInfo> {
        let s = self.shared.lock();
        s.open.then_some(PlaneInfo {
            width: s.width,
            height: s.height,
            transfer: s.output.transfer,
        })
    }

    /// The CPU path, for a front end that draws on both in its tests: refused `Busy` while
    /// a set is lent (the two paths share the buffers); else a frame drawn into the fake's one
    /// buffer, shown at once.
    fn present(
        &mut self,
        draw: &mut dyn FnMut(&mut Frame<'_>) -> bool,
    ) -> Result<Presented, PlaneError> {
        let mut s = self.shared.lock();
        if !s.open {
            return Err(PlaneError::NotReady);
        }
        if s.lent {
            return Err(PlaneError::Busy);
        }
        let (width, height, transfer, now) = (s.width, s.height, s.output.transfer, s.now);
        let stride = width * 4;
        let mut pixels = std::mem::take(&mut s.cpu);
        pixels.resize(stride as usize * height as usize, 0);
        let shown = match Frame::new(&mut pixels, width, height, stride, transfer) {
            Some(mut frame) => draw(&mut frame),
            None => false,
        };
        s.cpu = pixels;
        if shown {
            s.cpu_frames += 1;
        }
        Ok(Presented::new(shown, now))
    }

    /// Takes the plane off: a frame waiting is given back ([`Release::Hidden`]) now, the one
    /// on screen at the next flip ([`Release::OffScreen`]).
    fn hide(&mut self) -> Result<(), PlaneError> {
        self.shared.change(|s| {
            if !s.open {
                return Err(PlaneError::NotReady);
            }
            if let Some(w) = s.waiting.take() {
                s.push(GpuEvent::Released {
                    buffer: w.buffer,
                    why: Release::Hidden,
                });
            }
            s.hiding = s.on_screen.is_some();
            Ok(())
        })
    }

    fn gpu(&mut self) -> Option<&mut dyn GpuPlane> {
        Some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;

    /// 3840x2160 at 60 Hz, SDR.
    fn uhd60() -> Output {
        output(
            Mode {
                width: 3840,
                height: 2160,
                millihertz: 60_000,
            },
            Transfer::Sdr,
        )
    }

    /// 3840x2160 at 23.976 Hz, PQ.
    fn film() -> Output {
        output(
            Mode {
                width: 3840,
                height: 2160,
                millihertz: 23_976,
            },
            Transfer::Pq,
        )
    }

    fn submit(buffer: BufferId) -> Submit {
        Submit {
            buffer,
            fence: None,
            target: Target::Next,
        }
    }

    fn fenced(buffer: BufferId) -> Submit {
        Submit {
            buffer,
            fence: Some(fence().expect("a pipe")),
            target: Target::Next,
        }
    }

    fn drain(plane: &mut FakePlane) -> Vec<GpuEvent> {
        std::iter::from_fn(|| plane.next(Some(Duration::ZERO))).collect()
    }

    fn ids(set: &BufferSet) -> Vec<BufferId> {
        set.buffers.iter().map(|b| b.info.id).collect()
    }

    #[test]
    fn a_set_is_lent_whole_with_what_an_import_needs() {
        let display = FakeDisplay::new(uhd60());
        let mut plane = display.plane();
        let set = plane.lend().expect("lent");
        assert_eq!(set.set, display.set());
        assert_eq!(set.buffers.len(), BUFFERS as usize);
        for (i, b) in set.buffers.iter().enumerate() {
            assert_eq!(
                b.info,
                BufferInfo {
                    id: BufferId {
                        set: set.set,
                        index: i as u32
                    },
                    width: 1920,
                    height: 1080,
                    format: Format::Argb8888,
                    modifier: Modifier::Linear,
                    offset: 0,
                    pitch: 7680,
                }
            );
        }
        let fds: std::collections::HashSet<i32> =
            set.buffers.iter().map(|b| b.fd.as_raw_fd()).collect();
        assert_eq!(fds.len(), BUFFERS as usize, "a descriptor each");
        assert_eq!(plane.output(), Some(uhd60()));
        assert_eq!(
            plane.info().map(|i| (i.width, i.height)),
            Some(UI_SIZE),
            "the plane's size"
        );
        // lent again: the same buffers, new descriptors
        let again = plane.lend().expect("lent");
        assert_eq!(ids(&again), ids(&set));
    }

    #[test]
    fn a_buffer_is_the_core_s_from_its_submission_to_its_release() {
        let display = FakeDisplay::new(uhd60());
        let mut plane = display.plane();
        let set = plane.lend().expect("lent");
        let [a, b, _] = ids(&set)[..] else {
            panic!("three")
        };
        plane.submit(submit(a)).expect("taken");
        assert_eq!(plane.submit(submit(a)), Err(SubmitError::InUse), "twice");
        display.advance(uhd60().period);
        assert_eq!(display.on_screen(), Some(a));
        assert_eq!(
            plane.submit(submit(a)),
            Err(SubmitError::InUse),
            "on screen"
        );
        plane.submit(submit(b)).expect("taken");
        display.advance(uhd60().period);
        let events = drain(&mut plane);
        assert!(matches!(
            events.as_slice(),
            [
                GpuEvent::Shown { buffer: s1, .. },
                GpuEvent::Shown { buffer: s2, .. },
                GpuEvent::Released {
                    buffer: r,
                    why: Release::OffScreen
                },
            ] if *s1 == a && *s2 == b && *r == a
        ));
        plane.submit(submit(a)).expect("released, the UI's again");
        assert_eq!(plane.counters().submitted, 3);
        // a buffer past the set's, or of a set never lent
        let past = BufferId {
            set: set.set,
            index: BUFFERS,
        };
        assert_eq!(plane.submit(submit(past)), Err(SubmitError::Unknown));
        let future = BufferId {
            set: SetId(set.set.0 + 1),
            index: 0,
        };
        assert_eq!(plane.submit(submit(future)), Err(SubmitError::Unknown));
    }

    #[test]
    fn nothing_is_submitted_before_a_set_is_lent() {
        let display = FakeDisplay::new(uhd60());
        let mut plane = display.plane();
        let id = BufferId {
            set: display.set(),
            index: 0,
        };
        assert_eq!(plane.submit(submit(id)), Err(SubmitError::Unknown));
    }

    #[test]
    fn a_mode_change_revokes_the_set_and_its_buffers_are_refused() {
        let display = FakeDisplay::new(uhd60());
        let mut plane = display.plane();
        let old = plane.lend().expect("lent");
        let [a, b, _] = ids(&old)[..] else {
            panic!("three")
        };
        plane.submit(submit(a)).expect("taken");
        display.advance(uhd60().period);
        plane.submit(submit(b)).expect("taken");
        drain(&mut plane);
        display.set_mode(film());
        assert_eq!(
            drain(&mut plane),
            vec![
                GpuEvent::Revoked {
                    set: old.set,
                    why: Revoke::Mode
                },
                GpuEvent::Output(film()),
            ],
            "the waiting and the shown buffer not released one by one"
        );
        assert_eq!(display.on_screen(), None);
        assert_eq!(display.waiting(), None);
        assert_eq!(plane.submit(submit(a)), Err(SubmitError::Revoked));
        assert_eq!(plane.submit(submit(b)), Err(SubmitError::Revoked));
        let new = plane.lend().expect("lent");
        assert!(new.set > old.set);
        plane.submit(submit(ids(&new)[0])).expect("the new set's");
        // a mode set while the new set was never lent: nothing to revoke, nothing told
        display.set_mode(uhd60());
        drain(&mut plane);
        display.set_mode(film());
        assert_eq!(drain(&mut plane), vec![GpuEvent::Output(film())]);
    }

    #[test]
    fn flips_come_in_order_at_the_mode_s_period() {
        let display = FakeDisplay::new(film());
        let mut plane = display.plane();
        let set = plane.lend().expect("lent");
        let buffers = ids(&set);
        let mut shown = Vec::new();
        let mut free: VecDeque<BufferId> = buffers.iter().copied().collect();
        for _ in 0..10 {
            let buffer = free.pop_front().expect("a free buffer");
            plane.submit(submit(buffer)).expect("taken");
            assert_eq!(display.advance(film().period), 1);
            for e in drain(&mut plane) {
                match e {
                    GpuEvent::Shown {
                        buffer,
                        flip,
                        late_by,
                    } => {
                        assert_eq!(late_by, 0);
                        shown.push((buffer, flip));
                    }
                    GpuEvent::Released { buffer, why } => {
                        assert_eq!(why, Release::OffScreen);
                        free.push_back(buffer);
                    }
                    GpuEvent::Output(_) | GpuEvent::Revoked { .. } => panic!("{e:?}"),
                }
            }
        }
        assert_eq!(shown.len(), 10);
        for (i, pair) in shown.windows(2).enumerate() {
            let (a, b) = (pair[0].1, pair[1].1);
            assert_eq!(b.sequence, a.sequence + 1, "flip {i}");
            assert_eq!(b.at - a.at, film().period);
            assert_eq!(b.period, Duration::from_nanos(41_708_375));
        }
        assert_eq!(shown[0].1.sequence, 1);
        assert_eq!(shown[0].1.at, START + film().period);
        // the buffers went round in turn
        assert_eq!(shown[3].0, shown[0].0);
        assert_eq!(plane.last_flip(), Some(shown[9].1));
        // flips go on with nothing submitted, and their count across a mode change
        display.advance(film().period * 3);
        assert_eq!(plane.last_flip().map(|f| f.sequence), Some(13));
        display.set_mode(uhd60());
        display.advance(uhd60().period);
        let flip = plane.last_flip().expect("a flip");
        assert_eq!((flip.sequence, flip.period), (14, uhd60().period));
    }

    #[test]
    fn an_unfinished_frame_waits_and_the_shown_one_stays() {
        let display = FakeDisplay::new(uhd60());
        let mut plane = display.plane();
        let set = plane.lend().expect("lent");
        let [a, b, _] = ids(&set)[..] else {
            panic!("three")
        };
        plane.submit(submit(a)).expect("taken");
        display.advance(uhd60().period);
        drain(&mut plane);
        display.set_fence_delay(None);
        plane.submit(fenced(b)).expect("taken");
        assert_eq!(display.advance(uhd60().period * 3), 3);
        assert_eq!(display.on_screen(), Some(a), "the previous frame stays");
        assert!(drain(&mut plane).is_empty());
        display.signal_fences();
        display.advance(uhd60().period);
        let events = drain(&mut plane);
        let [
            GpuEvent::Shown {
                buffer, late_by, ..
            },
            GpuEvent::Released { .. },
        ] = events[..]
        else {
            panic!("{events:?}")
        };
        assert_eq!((buffer, late_by), (b, 3), "meant for flip 2, shown at 5");
        assert_eq!(plane.counters().late, 1);
        // a fence that signals within the refresh is on time
        display.set_fence_delay(Some(uhd60().period / 2));
        plane.submit(fenced(a)).expect("taken");
        display.advance(uhd60().period);
        assert!(matches!(
            drain(&mut plane)[..],
            [
                GpuEvent::Shown { late_by: 0, .. },
                GpuEvent::Released { .. }
            ]
        ));
    }

    #[test]
    fn a_frame_drawn_ahead_waits_for_its_flip() {
        let display = FakeDisplay::new(uhd60());
        let mut plane = display.plane();
        let set = plane.lend().expect("lent");
        plane
            .submit(Submit {
                buffer: ids(&set)[0],
                fence: None,
                target: Target::Flip { sequence: 3 },
            })
            .expect("taken");
        display.advance(uhd60().period * 2);
        assert_eq!(display.on_screen(), None);
        display.advance(uhd60().period);
        let events = drain(&mut plane);
        let [GpuEvent::Shown { flip, late_by, .. }] = events[..] else {
            panic!("{events:?}")
        };
        assert_eq!((flip.sequence, late_by), (3, 0));
    }

    #[test]
    fn a_newer_frame_replaces_a_waiting_one() {
        let display = FakeDisplay::new(uhd60());
        let mut plane = display.plane();
        let set = plane.lend().expect("lent");
        let [a, b, _] = ids(&set)[..] else {
            panic!("three")
        };
        plane.submit(submit(a)).expect("taken");
        plane.submit(submit(b)).expect("taken");
        assert_eq!(
            drain(&mut plane),
            vec![GpuEvent::Released {
                buffer: a,
                why: Release::Replaced
            }]
        );
        plane.submit(submit(a)).expect("the UI's again");
        display.advance(uhd60().period);
        assert_eq!(display.on_screen(), Some(a));
        assert_eq!(plane.counters().replaced, 2);
    }

    #[test]
    fn hiding_gives_back_the_waiting_frame_now_and_the_shown_one_at_the_flip() {
        let display = FakeDisplay::new(uhd60());
        let mut plane = display.plane();
        let set = plane.lend().expect("lent");
        let [a, b, _] = ids(&set)[..] else {
            panic!("three")
        };
        plane.submit(submit(a)).expect("taken");
        display.advance(uhd60().period);
        plane.submit(submit(b)).expect("taken");
        drain(&mut plane);
        plane.hide().expect("hidden");
        assert_eq!(
            drain(&mut plane),
            vec![GpuEvent::Released {
                buffer: b,
                why: Release::Hidden
            }]
        );
        assert_eq!(display.on_screen(), Some(a), "until the flip");
        display.advance(uhd60().period);
        assert_eq!(
            drain(&mut plane),
            vec![GpuEvent::Released {
                buffer: a,
                why: Release::OffScreen
            }]
        );
        assert_eq!(display.on_screen(), None);
    }

    #[test]
    fn a_refused_commit_gives_the_frame_back_and_keeps_the_shown_one() {
        let display = FakeDisplay::new(uhd60());
        let mut plane = display.plane();
        let set = plane.lend().expect("lent");
        let [a, b, _] = ids(&set)[..] else {
            panic!("three")
        };
        plane.submit(submit(a)).expect("taken");
        display.advance(uhd60().period);
        drain(&mut plane);
        display.refuse_next_commit(Some(22));
        plane.submit(submit(b)).expect("taken");
        display.advance(uhd60().period);
        assert_eq!(
            drain(&mut plane),
            vec![GpuEvent::Released {
                buffer: b,
                why: Release::Refused { errno: Some(22) }
            }]
        );
        assert_eq!(display.on_screen(), Some(a));
        assert_eq!(plane.counters().refused, 1);
    }

    #[test]
    fn a_closed_display_revokes_and_lends_nothing_until_it_opens() {
        let display = FakeDisplay::new(uhd60());
        let mut plane = display.plane();
        let set = plane.lend().expect("lent");
        display.close();
        assert_eq!(
            drain(&mut plane),
            vec![GpuEvent::Revoked {
                set: set.set,
                why: Revoke::Closed
            }]
        );
        assert_eq!(plane.lend().map(|s| s.set), Err(PlaneError::NotReady));
        assert_eq!(
            plane.submit(submit(ids(&set)[0])),
            Err(SubmitError::NotReady)
        );
        assert_eq!(plane.output(), None);
        assert_eq!(plane.info(), None);
        assert_eq!(display.advance(Duration::from_secs(1)), 0, "no flips");
        display.open();
        assert_eq!(drain(&mut plane), vec![GpuEvent::Output(uhd60())]);
        let new = plane.lend().expect("lent");
        assert!(new.set > set.set);
    }

    #[test]
    fn an_unread_output_is_replaced_by_a_newer_one() {
        let display = FakeDisplay::new(uhd60());
        let mut plane = display.plane();
        display.set_transfer(Transfer::Pq);
        display.set_transfer(Transfer::Hlg);
        let events = drain(&mut plane);
        let [GpuEvent::Output(out)] = events[..] else {
            panic!("{events:?}")
        };
        assert_eq!(out.transfer, Transfer::Hlg);
        assert_eq!(plane.info().map(|i| i.transfer), Some(Transfer::Hlg));
    }

    #[test]
    fn the_cpu_path_is_refused_while_a_set_is_lent() {
        let display = FakeDisplay::new(uhd60());
        let mut plane = display.plane();
        let drawn = plane.present(&mut |f| {
            f.pixels()[0] = 0xff;
            true
        });
        assert_eq!(drawn.map(|p| p.shown), Ok(true));
        assert_eq!(display.cpu_frames(), 1);
        assert!(plane.gpu().is_some(), "the fake offers the GPU path");
        plane.lend().expect("lent");
        let refused = plane.present(&mut |_| true);
        assert_eq!(refused, Err(PlaneError::Busy));
    }

    #[test]
    fn the_ui_s_thread_waits_for_a_flip_the_test_makes() {
        let display = FakeDisplay::new(uhd60());
        let mut plane = display.plane();
        let set = plane.lend().expect("lent");
        let a = ids(&set)[0];
        plane.submit(submit(a)).expect("taken");
        let ui = std::thread::spawn(move || plane.next(Some(Duration::from_secs(10))));
        std::thread::sleep(Duration::from_millis(20));
        display.advance(uhd60().period);
        let event = ui.join().expect("the UI's thread");
        assert!(matches!(event, Some(GpuEvent::Shown { buffer, .. }) if buffer == a));
    }
}
