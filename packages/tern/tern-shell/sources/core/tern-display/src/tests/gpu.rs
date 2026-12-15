// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The GPU path of the UI plane on the fake Pi: what is lent, when a submitted buffer goes out
//! (its fence, its target, who commits), what the UI is told, and that the video's commit
//! never waits on the UI.

use std::io::Write;
use std::os::fd::{AsRawFd, OwnedFd};
use std::time::Instant;

use super::*;
use crate::display::gpu::*;

const WAIT: Option<Duration> = Some(Duration::from_millis(200));

/// A fence the test signals: a pipe's read end, readable once a byte is written.
struct Fence {
    write: std::io::PipeWriter,
}

impl Fence {
    fn new() -> (Fence, OwnedFd) {
        let (read, write) = std::io::pipe().unwrap();
        (Fence { write }, read.into())
    }

    fn signal(&mut self) {
        self.write.write_all(&[1]).unwrap();
    }

    /// Whether the display has closed its end.
    fn closed(&mut self) -> bool {
        matches!(self.write.write_all(&[1]), Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe)
    }
}

fn ui_fb(c: &[(u32, u32, u64)]) -> Option<u64> {
    value(c, OVERLAY, prop::OVERLAY_BASE + prop::FB_ID)
}

fn last_commit(s: &Arc<Mutex<FakeState>>) -> Commit {
    st(s).commits.last().cloned().unwrap()
}

type Commit = (Vec<(u32, u32, u64)>, u32);

fn shown(e: Option<GpuEvent>) -> (u32, GpuFlip, u64) {
    match e {
        Some(GpuEvent::Shown {
            index,
            flip,
            late_by,
            ..
        }) => (index, flip, late_by),
        other => panic!("not a Shown: {other:?}"),
    }
}

fn released(e: Option<GpuEvent>) -> (u32, GpuRelease) {
    match e {
        Some(GpuEvent::Released { index, why, .. }) => (index, why),
        other => panic!("not a Released: {other:?}"),
    }
}

fn playing(d: &Display, released: &Arc<AtomicUsize>) {
    d.set_output(&sdr_1080p24(), Some(frame(1, released, false)))
        .unwrap();
    d.wait_event(Duration::from_millis(100)).unwrap();
    d.set_driven(true);
}

#[test]
fn the_ui_buffers_are_lent_as_dma_bufs_and_the_cpu_path_waits() {
    let (d, _s) = open();
    let set = d.gpu_lend().unwrap();
    assert_eq!(set.set, 1);
    assert_eq!(set.buffers.len(), 3);
    for (i, b) in set.buffers.iter().enumerate() {
        assert_eq!(
            (b.index, b.width, b.height, b.pitch),
            (i as u32, 64, 36, 256)
        );
    }
    let fds: Vec<i32> = set.buffers.iter().map(|b| b.fd.as_raw_fd()).collect();
    assert!(fds[0] != fds[1] && fds[1] != fds[2]);
    assert!(d.gpu_lent());
    // one front end at a time
    assert!(d.ui_surface().is_none());
    // lent again: the same set, new descriptors of the UI's own
    let again = d.gpu_lend().unwrap();
    assert_eq!(again.set, 1);
    assert!(
        again
            .buffers
            .iter()
            .all(|b| !fds.contains(&b.fd.as_raw_fd()))
    );
    drop(set);
    d.gpu_return();
    assert!(!d.gpu_lent());
    let surface = d.ui_surface().expect("the CPU path again");
    drop(surface);
    // nothing to submit to now
    assert_eq!(
        d.gpu_submit(1, 0, None, GpuTarget::Next),
        Err(GpuSubmitError::NotLent)
    );
}

#[test]
fn while_idle_a_frame_goes_up_once_its_fence_signals_and_the_old_one_stays_till_then() {
    let (d, s) = open();
    d.gpu_lend().unwrap();
    // no fence: out at once, in a non-blocking commit with a flip event
    d.gpu_submit(1, 0, None, GpuTarget::Next).unwrap();
    let (c, flags) = last_commit(&s);
    assert_eq!(flags, ATOMIC_NONBLOCK | PAGE_FLIP_EVENT);
    let fb0 = ui_fb(&c).expect("the UI plane");
    assert_eq!(
        value(&c, OVERLAY, prop::OVERLAY_BASE + prop::CRTC_W),
        Some(3840)
    );
    let (index, first, late) = shown(d.gpu_next(WAIT));
    assert_eq!((index, late), (0, 0));
    assert_eq!(d.gpu_last_flip(), Some(first));
    assert_eq!(first.period_ns, 16_666_667);
    // a fence not signalled: nothing goes out, the frame on screen stays
    let (mut fence, fd) = Fence::new();
    let n = st(&s).commits.len();
    d.gpu_submit(1, 1, Some(fd), GpuTarget::Next).unwrap();
    assert_eq!(d.gpu_next(Some(Duration::from_millis(30))), None);
    assert_eq!(st(&s).commits.len(), n, "no commit for an unfinished frame");
    assert_eq!(ui_fb(&last_commit(&s).0), Some(fb0));
    // a buffer of the core's is refused
    assert_eq!(
        d.gpu_submit(1, 0, None, GpuTarget::Next),
        Err(GpuSubmitError::InUse)
    );
    fence.signal();
    let (index, flip, late) = shown(d.gpu_next(WAIT));
    assert_eq!((index, late), (1, 0));
    assert!(flip.sequence > first.sequence);
    assert_ne!(ui_fb(&last_commit(&s).0), Some(fb0));
    assert_eq!(released(d.gpu_next(WAIT)), (0, GpuRelease::OffScreen));
    assert!(fence.closed(), "the fence is closed once it has signalled");
    let c = d.gpu_counters();
    assert_eq!((c.submitted, c.shown, c.late), (2, 2, 0));
}

#[test]
fn a_newer_submission_replaces_one_waiting_and_its_fence_is_closed() {
    let (d, _s) = open();
    d.gpu_lend().unwrap();
    let (mut a, fa) = Fence::new();
    let (_b, fb) = Fence::new();
    d.gpu_submit(1, 0, Some(fa), GpuTarget::Next).unwrap();
    d.gpu_submit(1, 1, Some(fb), GpuTarget::Next).unwrap();
    assert_eq!(released(d.gpu_next(WAIT)), (0, GpuRelease::Replaced));
    assert!(a.closed());
    assert_eq!(d.gpu_counters().replaced, 1);
    // 0 is the UI's again; 1 is still the core's
    assert_eq!(
        d.gpu_submit(1, 1, None, GpuTarget::Next),
        Err(GpuSubmitError::InUse)
    );
    d.gpu_submit(1, 0, None, GpuTarget::Next).unwrap();
    assert_eq!(released(d.gpu_next(WAIT)), (1, GpuRelease::Replaced));
    assert_eq!(shown(d.gpu_next(WAIT)).0, 0);
    // refusals
    assert_eq!(
        d.gpu_submit(0, 1, None, GpuTarget::Next),
        Err(GpuSubmitError::Revoked)
    );
    assert_eq!(
        d.gpu_submit(2, 1, None, GpuTarget::Next),
        Err(GpuSubmitError::Unknown)
    );
    assert_eq!(
        d.gpu_submit(1, 3, None, GpuTarget::Next),
        Err(GpuSubmitError::Unknown)
    );
}

#[test]
fn the_video_s_commit_never_waits_on_the_ui() {
    let (d, s) = open();
    let rel = Arc::new(AtomicUsize::new(0));
    playing(&d, &rel);
    d.gpu_lend().unwrap();
    let (mut fence, fd) = Fence::new();
    d.gpu_submit(1, 0, Some(fd), GpuTarget::Next).unwrap();
    // the presenter's frames go out without the UI's while its fence hasn't signalled
    for n in 2..5 {
        let started = Instant::now();
        assert!(d.present(frame(n, &rel, false)).unwrap().is_none());
        assert!(started.elapsed() < Duration::from_millis(50));
        let (c, flags) = last_commit(&s);
        assert_eq!(flags, ATOMIC_NONBLOCK | PAGE_FLIP_EVENT);
        assert!(value(&c, PRIMARY, prop::PRIMARY_BASE + prop::FB_ID).is_some());
        assert!(
            c.iter().all(|&(o, _, _)| o != OVERLAY),
            "nothing of the UI's plane, no fence: {c:?}"
        );
        d.wait_event(Duration::from_millis(100)).unwrap().unwrap();
    }
    // nothing for the UI meanwhile (and the presenter's events are not taken from it)
    assert_eq!(d.gpu_next(Some(Duration::ZERO)), None);
    fence.signal();
    assert!(d.present(frame(5, &rel, false)).unwrap().is_none());
    let c = last_commit(&s).0;
    assert!(value(&c, PRIMARY, prop::PRIMARY_BASE + prop::FB_ID).is_some());
    assert!(
        ui_fb(&c).is_some(),
        "the finished frame rides on the video's commit"
    );
    let ev = d.wait_event(Duration::from_millis(100)).unwrap().unwrap();
    let (index, flip, late) = shown(d.gpu_next(Some(Duration::ZERO)));
    assert_eq!(index, 0);
    assert_eq!(
        late, 3,
        "meant for the flip after its submission, shown three later"
    );
    assert_eq!(flip.time_us, ev.time_us);
    assert_eq!(d.gpu_counters().late, 1);
}

#[test]
fn a_refused_ui_frame_never_costs_the_video_its_frame() {
    let (d, s) = open();
    let rel = Arc::new(AtomicUsize::new(0));
    playing(&d, &rel);
    d.gpu_lend().unwrap();
    d.gpu_submit(1, 0, None, GpuTarget::Next).unwrap();
    st(&s).fail_commits = 1;
    assert!(d.present(frame(2, &rel, false)).unwrap().is_none());
    let c = last_commit(&s).0;
    assert!(value(&c, PRIMARY, prop::PRIMARY_BASE + prop::FB_ID).is_some());
    assert_eq!(ui_fb(&c), None, "again without the UI's frame");
    assert_eq!(
        released(d.gpu_next(Some(Duration::ZERO))),
        (
            0,
            GpuRelease::Refused {
                errno: Some(libc::EINVAL)
            }
        )
    );
    assert_eq!(d.gpu_counters().refused, 1);
}

#[test]
fn the_flip_count_never_goes_back_and_a_mode_change_keeps_the_set() {
    let (d, s) = open();
    // the kernel's count starts again at each modeset
    st(&s).modeset_sequence = Some(0);
    let set = d.gpu_lend().unwrap();
    d.gpu_submit(1, 0, None, GpuTarget::Next).unwrap();
    let (_, before, _) = shown(d.gpu_next(WAIT));
    // a file in 1080p24: the buffers are kept and scaled, the UI told of the output
    let rel = Arc::new(AtomicUsize::new(0));
    d.set_output(&sdr_1080p24(), Some(frame(1, &rel, false)))
        .unwrap();
    let c = st(&s)
        .commits
        .iter()
        .rev()
        .find(|(c, _)| value(c, CRTC, prop::MODE_ID).is_some())
        .cloned()
        .unwrap()
        .0;
    assert!(ui_fb(&c).is_some(), "the UI's frame in the modeset");
    assert_eq!(
        value(&c, OVERLAY, prop::OVERLAY_BASE + prop::CRTC_W),
        Some(1920)
    );
    match d.gpu_next(WAIT) {
        Some(GpuEvent::Output(out)) => {
            assert_eq!(out.mode.vdisplay, 1080);
            assert_eq!(out.transfer, UiTransfer::Sdr);
            assert_eq!(out.period_ns, period_ns(&sdr_1080p24().mode));
        }
        other => panic!("not an Output: {other:?}"),
    }
    assert_eq!(d.gpu_output().mode.hdisplay, 1920);
    d.wait_event(Duration::from_millis(100)).unwrap();
    // the same set, the same buffers: no revocation
    d.gpu_submit(set.set, 1, None, GpuTarget::Next).unwrap();
    let (index, after, _) = shown(d.gpu_next(WAIT));
    assert_eq!(index, 1);
    assert!(
        after.sequence > before.sequence,
        "{after:?} after {before:?}"
    );
    assert!(st(&s).sequence < 10, "the fake's own count did start again");
    assert_eq!(after.period_ns, period_ns(&sdr_1080p24().mode));
    assert_eq!(released(d.gpu_next(WAIT)), (0, GpuRelease::OffScreen));
    // and while playing, the presenter's flips go on counting up
    d.set_driven(true);
    let mut last = after.sequence;
    for n in 2..5 {
        assert!(d.present(frame(n, &rel, false)).unwrap().is_none());
        d.wait_event(Duration::from_millis(100)).unwrap().unwrap();
        let f = d.gpu_last_flip().unwrap();
        assert_eq!(f.sequence, last + 1);
        last = f.sequence;
    }
}

#[test]
fn a_frame_drawn_ahead_waits_for_its_flip() {
    let (d, _s) = open();
    d.gpu_lend().unwrap();
    d.gpu_submit(1, 0, None, GpuTarget::Next).unwrap();
    let (_, first, _) = shown(d.gpu_next(WAIT));
    let target = first.sequence + 3;
    d.gpu_submit(1, 1, None, GpuTarget::Flip(target)).unwrap();
    let (index, flip, late) = shown(d.gpu_next(WAIT));
    assert_eq!((index, flip.sequence, late), (1, target, 0));
}

#[test]
fn hiding_gives_back_what_waits_now_and_what_is_on_screen_at_the_flip() {
    let (d, _s) = open();
    d.gpu_lend().unwrap();
    d.gpu_submit(1, 0, None, GpuTarget::Next).unwrap();
    shown(d.gpu_next(WAIT));
    let (_f, fd) = Fence::new();
    d.gpu_submit(1, 1, Some(fd), GpuTarget::Next).unwrap();
    d.hide_ui().unwrap();
    assert_eq!(released(d.gpu_next(WAIT)), (1, GpuRelease::Hidden));
    assert_eq!(released(d.gpu_next(WAIT)), (0, GpuRelease::OffScreen));
    assert_eq!(d.gpu_next(Some(Duration::from_millis(10))), None);
}

#[test]
fn given_back_the_buffers_serve_the_cpu_path_again() {
    let (d, s) = open();
    d.gpu_lend().unwrap();
    d.gpu_submit(1, 0, None, GpuTarget::Next).unwrap();
    shown(d.gpu_next(WAIT));
    let (mut f, fd) = Fence::new();
    d.gpu_submit(1, 1, Some(fd), GpuTarget::Next).unwrap();
    d.gpu_return();
    assert!(f.closed(), "the waiting submission's fence goes with it");
    // the GPU's last frame stays up until the text UI's first replaces it
    let gpu_fb = ui_fb(&last_commit(&s).0);
    let surface = d.ui_surface().unwrap();
    d.submit_ui(surface).unwrap();
    let (c, flags) = last_commit(&s);
    assert_eq!(flags, 0, "the CPU path's own blocking commit");
    assert!(ui_fb(&c).is_some() && ui_fb(&c) != gpu_fb);
    // and a GPU front end can have them again
    assert_eq!(d.gpu_lend().unwrap().set, 1);
}

// --- after the review (2026-12-15) ---

#[test]
fn after_an_idle_gap_the_next_frame_is_on_time() {
    let (d, s) = open();
    st(&s).follow_real_time();
    d.gpu_lend().unwrap();
    d.gpu_submit(1, 0, None, GpuTarget::Next).unwrap();
    assert_eq!(shown(d.gpu_next(WAIT)).2, 0);
    // the UI idle for a while: no events meanwhile, the flips go on
    std::thread::sleep(Duration::from_millis(150));
    d.gpu_submit(1, 1, None, GpuTarget::Next).unwrap();
    let (index, flip, late) = shown(d.gpu_next(WAIT));
    assert_eq!((index, late), (1, 0), "{flip:?}");
    released(d.gpu_next(WAIT));
    // a target the UI reckons by time from the last flip it saw is met at that flip
    std::thread::sleep(Duration::from_millis(100));
    let last = d.gpu_last_flip().unwrap();
    let since = d.now_us() - last.time_us;
    let target = last.sequence + (since as u64 * 1000) / last.period_ns + 3;
    d.gpu_submit(1, 0, None, GpuTarget::Flip(target)).unwrap();
    let (index, flip, late) = shown(d.gpu_next(WAIT));
    assert_eq!(index, 0);
    // never early; on time unless this test's thread was held up for two refreshes
    assert!(flip.sequence >= target, "{flip:?} for {target}");
    assert_eq!(late, flip.sequence - target);
}

#[test]
fn a_buffer_the_gpu_still_writes_stays_out_whatever_fence_came_with_it() {
    let (d, s) = open();
    let rel = Arc::new(AtomicUsize::new(0));
    playing(&d, &rel);
    d.gpu_lend().unwrap();
    let fbs = st(&s).dumbs_of(64, 36);
    assert_eq!(fbs.len(), 3);
    // no fence given, but the buffer's own fences unsignalled (implicit sync would hold the
    // commit): the video goes out without it
    st(&s).set_busy(fbs[0], true);
    d.gpu_submit(1, 0, None, GpuTarget::Next).unwrap();
    for n in 2..4 {
        assert!(d.present(frame(n, &rel, false)).unwrap().is_none());
        let c = last_commit(&s).0;
        assert!(c.iter().all(|&(o, _, _)| o != OVERLAY), "{c:?}");
        d.wait_event(Duration::from_millis(100)).unwrap().unwrap();
    }
    st(&s).set_busy(fbs[0], false);
    assert!(d.present(frame(4, &rel, false)).unwrap().is_none());
    assert_eq!(ui_fb(&last_commit(&s).0), Some(u64::from(fbs[0])));
    d.wait_event(Duration::from_millis(100)).unwrap().unwrap();
    assert_eq!(shown(d.gpu_next(Some(Duration::ZERO))).0, 0);

    // idle: it waits on the buffer, without a hot loop, and goes up once it is done
    let (d, s) = open();
    d.gpu_lend().unwrap();
    let fbs = st(&s).dumbs_of(64, 36);
    st(&s).set_busy(fbs[1], true);
    let n = st(&s).commits.len();
    d.gpu_submit(1, 1, None, GpuTarget::Next).unwrap();
    assert_eq!(d.gpu_next(Some(Duration::from_millis(30))), None);
    assert_eq!(st(&s).commits.len(), n);
    st(&s).set_busy(fbs[1], false);
    assert_eq!(shown(d.gpu_next(WAIT)).0, 1);
}

#[test]
fn a_refused_ui_frame_doesn_t_take_the_subtitle_and_is_blamed_only_when_at_fault() {
    let (d, s) = open();
    let rel = Arc::new(AtomicUsize::new(0));
    playing(&d, &rel);
    d.gpu_lend().unwrap();
    let line = Rect {
        x: 400,
        y: 900,
        w: 1120,
        h: 100,
    };
    let sub = d
        .subtitle_buffer(&sub_image(Canvas::Track { w: 1920, h: 1080 }, line))
        .unwrap()
        .unwrap();
    d.show_subtitle(Some(sub)).unwrap();
    d.gpu_submit(1, 0, None, GpuTarget::Next).unwrap();
    // the kernel refuses the UI plane's picture
    st(&s).refuse_plane = Some((OVERLAY, libc::EINVAL));
    assert!(d.present(frame(2, &rel, false)).unwrap().is_none());
    let c = last_commit(&s).0;
    assert!(value(&c, PRIMARY, prop::PRIMARY_BASE + prop::FB_ID).is_some());
    assert!(
        value(&c, OVERLAY2, prop::OVERLAY2_BASE + prop::FB_ID).is_some_and(|fb| fb > 0),
        "the subtitle stays"
    );
    assert_eq!(ui_fb(&c), None);
    assert!(d.subtitle_shown().is_some());
    assert_eq!(
        released(d.gpu_next(Some(Duration::ZERO))),
        (
            0,
            GpuRelease::Refused {
                errno: Some(libc::EINVAL)
            }
        )
    );
    st(&s).refuse_plane = None;
    d.wait_event(Duration::from_millis(100)).unwrap().unwrap();

    // refused with and without it: not the UI's fault; it waits for the next commit
    d.gpu_submit(1, 1, None, GpuTarget::Next).unwrap();
    st(&s).fail_commits = 2;
    assert!(d.present(frame(3, &rel, false)).is_err());
    assert_eq!(d.gpu_next(Some(Duration::ZERO)), None);
    assert_eq!(d.gpu_counters().refused, 1);
    assert!(d.present(frame(4, &rel, false)).unwrap().is_none());
    assert!(ui_fb(&last_commit(&s).0).is_some());
    d.wait_event(Duration::from_millis(100)).unwrap().unwrap();
    assert_eq!(shown(d.gpu_next(Some(Duration::ZERO))).0, 1);
}

#[test]
fn waiting_never_spins_and_a_broken_fence_is_taken_as_done() {
    // a fence that hangs up (not a sync_file, or its writer gone) never turns readable:
    // taken as done, the frame goes up
    let (d, s) = open();
    d.gpu_lend().unwrap();
    let (read, write) = std::io::pipe().unwrap();
    drop(write);
    d.gpu_submit(1, 0, Some(read.into()), GpuTarget::Next)
        .unwrap();
    assert_eq!(shown(d.gpu_next(WAIT)).0, 0);
    // a finished frame for a flip ahead, and no vblank events to be had: the wait sleeps
    st(&s).fail_vblanks = true;
    let last = d.gpu_last_flip().unwrap().sequence;
    let (mut f, fd) = Fence::new();
    f.signal();
    d.gpu_submit(1, 1, Some(fd), GpuTarget::Flip(last + 5))
        .unwrap();
    let reads = st(&s).event_reads;
    assert_eq!(d.gpu_next(Some(Duration::from_millis(60))), None);
    let passes = st(&s).event_reads - reads;
    assert!(passes < 30, "{passes} passes in 60 ms");
    // with the time moving, the target comes by time
    let (d, s) = open();
    st(&s).follow_real_time();
    st(&s).fail_vblanks = true;
    d.gpu_lend().unwrap();
    d.gpu_submit(1, 0, None, GpuTarget::Next).unwrap();
    let (_, first, _) = shown(d.gpu_next(WAIT));
    d.gpu_submit(1, 1, None, GpuTarget::Flip(first.sequence + 4))
        .unwrap();
    let (index, flip, _) = shown(d.gpu_next(WAIT));
    assert_eq!(index, 1);
    assert!(flip.sequence >= first.sequence + 4);
}
