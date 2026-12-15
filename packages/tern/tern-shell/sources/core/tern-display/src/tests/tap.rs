// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The video tap on the fake Pi: off by default and without effect, what a tap lends, how long
//! a frame is held for it, the bound, and the frames it can't lend.

use std::io::Write;
use std::os::fd::{AsRawFd, OwnedFd};

use super::*;
use crate::display::gpu::*;
use crate::display::tap::*;
use crate::sys;
use tern_core::colour::{ColourTags, Matrix, Primaries, Range, Transfer};

/// A decoder's frame with a real dma-buf stand-in (a pipe's read end, so the tap's duplicate
/// is real), held as its decoder allows.
struct Decoded {
    inner: Box<dyn PrimeFrame>,
    holdable: Holdable,
    _fd: OwnedFd,
}

impl PrimeFrame for Decoded {
    fn desc(&self) -> &PrimeDesc {
        self.inner.desc()
    }
    fn holdable(&self) -> Holdable {
        self.holdable
    }
}

fn decoded(released: &Arc<AtomicUsize>, holdable: Holdable) -> Box<dyn PrimeFrame> {
    let (read, _write) = std::io::pipe().unwrap();
    let fd: OwnedFd = read.into();
    Box::new(Decoded {
        inner: frame_sized(fd.as_raw_fd(), released, false, 1920, 1080),
        holdable,
        _fd: fd,
    })
}

/// A fence the test signals.
fn fence() -> (std::io::PipeWriter, OwnedFd) {
    let (read, write) = std::io::pipe().unwrap();
    (write, read.into())
}

fn events(d: &Display) -> Vec<GpuEvent> {
    std::iter::from_fn(|| d.gpu_next(Some(Duration::ZERO))).collect()
}

fn news(d: &Display) -> Vec<TapNews> {
    events(d)
        .into_iter()
        .filter_map(|e| match e {
            GpuEvent::Video(n) => Some(n),
            _ => None,
        })
        .collect()
}

/// A file plays: its first frame up, the presenter driving.
fn play(d: &Display, first: Box<dyn PrimeFrame>) {
    d.set_output(&sdr_1080p24(), Some(first)).unwrap();
    d.wait_event(Duration::from_millis(100)).unwrap();
    d.set_driven(true);
}

/// One refresh with a new frame, flipped.
fn show(d: &Display, f: Box<dyn PrimeFrame>) {
    assert!(d.present(f).unwrap().is_none(), "the frame went up");
    d.wait_event(Duration::from_millis(100)).unwrap().unwrap();
}

#[test]
fn a_decoder_opened_with_the_tap_on_has_tap_hold_frames_more() {
    assert_eq!(tap_extra_frames(8, false), 8);
    assert_eq!(tap_extra_frames(8, true), 8 + TAP_HOLD);
    assert_eq!(
        tap_extra_frames(0, true),
        0,
        "0 leaves the pool to the decoder"
    );
    assert_eq!(TAP_HOLD, 2);
}

#[test]
fn off_by_default_nothing_is_told_or_held() {
    let (d, s) = open();
    d.gpu_lend().unwrap();
    assert!(!d.tap_wanted());
    let released = Arc::new(AtomicUsize::new(0));
    play(&d, decoded(&released, Holdable::Yes));
    show(&d, decoded(&released, Holdable::Yes));
    assert!(matches!(d.tap(), Err(TapRefused::Off)));
    assert!(news(&d).is_empty());
    // the first frame went back at the second's flip, as without a tap
    assert_eq!(released.load(Ordering::SeqCst), 1);
    assert_eq!(d.tap_held(), 0);
    let _ = s;
}

#[test]
fn the_commits_and_the_frames_releases_are_the_same_with_the_tap_on_and_untaken() {
    // the same frames shown three ways: no set lent, a set lent with the tap off, the tap on
    // and nothing taken; the commits and the moments each frame goes back must not differ
    let run = |lend: bool, tap: bool| {
        let (d, s) = open();
        if lend {
            d.gpu_lend().unwrap();
        }
        if tap {
            assert!(d.tap_set(true));
        }
        let released = Arc::new(AtomicUsize::new(0));
        play(&d, decoded(&released, Holdable::Yes));
        let mut trace = Vec::new();
        for _ in 0..5 {
            show(&d, decoded(&released, Holdable::Yes));
            d.idle_refresh().unwrap();
            let _ = d.wait_event(Duration::from_millis(100)).unwrap();
            trace.push(released.load(Ordering::SeqCst));
        }
        d.clear_video().unwrap();
        trace.push(released.load(Ordering::SeqCst));
        let commits: Vec<_> = st(&s)
            .commits
            .iter()
            .map(|(c, flags)| {
                // the UI plane's props left out (a lent set's buffers come first), and the
                // object ids, which a lent set's framebuffers and blobs move on: whether one
                // is set, not which
                let id_props = [prop::MODE_ID, prop::PRIMARY_BASE + prop::FB_ID];
                let video: Vec<_> = c
                    .iter()
                    .filter(|(o, _, _)| *o != OVERLAY)
                    .map(|&(o, p, v)| {
                        (
                            o,
                            p,
                            if id_props.contains(&p) {
                                u64::from(v != 0)
                            } else {
                                v
                            },
                        )
                    })
                    .collect();
                (video, *flags)
            })
            .collect();
        (trace, commits)
    };
    let plain = run(false, false);
    assert_eq!(plain.0, vec![1, 2, 3, 4, 5, 6]);
    assert_eq!(run(true, false), plain);
    assert_eq!(run(true, true), plain);
}

#[test]
fn a_tap_holds_its_frame_past_its_flip_until_given_back() {
    let (d, _s) = open();
    d.gpu_lend().unwrap();
    assert!(d.tap_set(true));
    assert!(d.tap_wanted());
    assert_eq!(news(&d), vec![TapNews::Stopped]);
    let released = Arc::new(AtomicUsize::new(0));
    d.set_video_colour(Some(VideoColour {
        tags: ColourTags {
            primaries: Primaries::Bt709,
            transfer: Transfer::Bt709,
            matrix: Matrix::Unspecified,
            range: Range::Unspecified,
        },
        hdr: None,
    }));
    play(&d, decoded(&released, Holdable::Yes));
    let first = match news(&d).as_slice() {
        [TapNews::Picture { picture, flip }] => {
            assert_eq!(Some(*flip), d.gpu_last_flip());
            *picture
        }
        other => panic!("{other:?}"),
    };
    let t = d.tap().unwrap();
    assert_eq!(t.picture, first);
    assert_eq!((t.format, t.width, t.height), (formats::NV12, 1920, 1080));
    assert_eq!((t.crop_width, t.crop_height), (1920, 1080));
    assert_eq!(t.modifier, formats::sand128_col_height(1088));
    assert_eq!(t.planes.len(), 2);
    assert_eq!(t.objects.len(), 1);
    assert_eq!(t.colour.matrix, Matrix::Bt709, "the plane's matrix");
    assert_eq!(t.colour.range, Range::Limited, "the plane's range");
    assert_eq!(t.colour.primaries, Primaries::Bt709, "the stream's");
    assert!(t.hdr.is_none());
    // the descriptor is a duplicate, the caller's own
    assert_ne!(t.objects[0].fd.as_raw_fd(), 0);
    // the next frame goes up: the tapped one stays held, the screen's hold is gone
    show(&d, decoded(&released, Holdable::Yes));
    assert_eq!(released.load(Ordering::SeqCst), 0);
    assert!(matches!(
        news(&d).as_slice(),
        [TapNews::Picture { picture, .. }] if *picture > first
    ));
    // given back with a fence: held until it signals, let go at the next refresh after
    let (mut signal, f) = fence();
    d.untap(t.tap, Some(f));
    d.idle_refresh().unwrap();
    assert_eq!(released.load(Ordering::SeqCst), 0);
    assert_eq!(d.tap_held(), 1);
    signal.write_all(&[1]).unwrap();
    let _ = d.wait_event(Duration::from_millis(100)).unwrap();
    d.idle_refresh().unwrap();
    assert_eq!(released.load(Ordering::SeqCst), 1);
    assert_eq!(d.tap_held(), 0);
    // given back again: ignored
    d.untap(t.tap, None);
}

#[test]
fn a_tap_of_the_frame_still_on_screen_given_back_keeps_it_on_screen() {
    let (d, _s) = open();
    d.gpu_lend().unwrap();
    d.tap_set(true);
    let released = Arc::new(AtomicUsize::new(0));
    play(&d, decoded(&released, Holdable::Yes));
    let a = d.tap().unwrap();
    let b = d.tap().unwrap();
    assert_eq!(a.picture, b.picture, "the same picture, the same id");
    assert_ne!(a.tap, b.tap);
    d.untap(a.tap, None);
    d.untap(b.tap, None);
    assert_eq!(
        released.load(Ordering::SeqCst),
        0,
        "the screen still holds it"
    );
    show(&d, decoded(&released, Holdable::Yes));
    assert_eq!(released.load(Ordering::SeqCst), 1);
}

#[test]
fn at_most_tap_hold_frames_are_held_given_back_ones_waiting_counted() {
    let (d, _s) = open();
    d.gpu_lend().unwrap();
    d.tap_set(true);
    let released = Arc::new(AtomicUsize::new(0));
    play(&d, decoded(&released, Holdable::Yes));
    let mut taps = Vec::new();
    for _ in 0..TAP_HOLD {
        taps.push(d.tap().unwrap());
        show(&d, decoded(&released, Holdable::Yes));
    }
    assert!(matches!(d.tap(), Err(TapRefused::Limit)));
    // the frames out of the decoder beyond the screen's: TAP_HOLD at most
    assert_eq!(released.load(Ordering::SeqCst), 0);
    let (mut signal, f) = fence();
    d.untap(taps[0].tap, Some(f));
    assert!(matches!(d.tap(), Err(TapRefused::Limit)), "its fence waits");
    signal.write_all(&[1]).unwrap();
    assert!(d.tap().is_ok());
    assert_eq!(released.load(Ordering::SeqCst), 1);
}

#[test]
fn a_tap_outliving_its_decoder_is_revoked_and_refused_after() {
    let (d, _s) = open();
    d.gpu_lend().unwrap();
    d.tap_set(true);
    let released = Arc::new(AtomicUsize::new(0));
    play(&d, decoded(&released, Holdable::Yes));
    let t = d.tap().unwrap();
    show(&d, decoded(&released, Holdable::Yes));
    let (_signal, f) = fence();
    let u = d.tap().unwrap();
    d.untap(u.tap, Some(f));
    news(&d);
    // the decoder closes: every frame goes at once, the tap still held told as revoked; the
    // one given back (its fence unsignalled) goes untold
    d.clear_video().unwrap();
    assert_eq!(released.load(Ordering::SeqCst), 2);
    assert_eq!(
        news(&d),
        vec![TapNews::Revoked { tap: t.tap }, TapNews::Stopped]
    );
    assert_eq!(d.tap_held(), 0);
    assert!(matches!(d.tap(), Err(TapRefused::NoPicture)));
    d.untap(t.tap, None);
    // the duplicate is still a valid descriptor: what is sampled is undefined, never freed
    assert!(sys::poll_any_ready(&[t.objects[0].fd.as_raw_fd()], Duration::ZERO).is_ok());
}

#[test]
fn a_decoder_reopening_or_the_tap_off_revokes_too() {
    let (d, _s) = open();
    d.gpu_lend().unwrap();
    d.tap_set(true);
    let released = Arc::new(AtomicUsize::new(0));
    play(&d, decoded(&released, Holdable::Yes));
    let t = d.tap().unwrap();
    news(&d);
    d.forget_buffers();
    assert_eq!(news(&d), vec![TapNews::Revoked { tap: t.tap }]);
    let t = d.tap().unwrap();
    assert!(!d.tap_set(false));
    assert!(!d.tap_wanted());
    assert_eq!(news(&d), vec![TapNews::Revoked { tap: t.tap }]);
    // off: nothing more told
    show(&d, decoded(&released, Holdable::Yes));
    assert!(news(&d).is_empty());
    assert_eq!(released.load(Ordering::SeqCst), 1);
}

#[test]
fn the_tap_goes_with_the_set() {
    let (d, _s) = open();
    assert!(!d.tap_set(true), "no set lent: no tap");
    d.gpu_lend().unwrap();
    d.tap_set(true);
    let released = Arc::new(AtomicUsize::new(0));
    play(&d, decoded(&released, Holdable::Yes));
    let _t = d.tap().unwrap();
    show(&d, decoded(&released, Holdable::Yes));
    assert_eq!(released.load(Ordering::SeqCst), 0);
    d.gpu_return();
    assert!(!d.tap_wanted());
    assert_eq!(released.load(Ordering::SeqCst), 1);
}

#[test]
fn software_frames_and_frames_without_room_are_unavailable_told_once() {
    let (d, _s) = open();
    d.gpu_lend().unwrap();
    d.tap_set(true);
    news(&d);
    let released = Arc::new(AtomicUsize::new(0));
    play(&d, decoded(&released, Holdable::Software));
    show(&d, decoded(&released, Holdable::Software));
    assert_eq!(
        news(&d),
        vec![TapNews::Unavailable(TapUnavailable::Software)]
    );
    assert!(matches!(
        d.tap(),
        Err(TapRefused::Unavailable(TapUnavailable::Software))
    ));
    show(&d, decoded(&released, Holdable::NoRoom));
    assert_eq!(news(&d), vec![TapNews::Unavailable(TapUnavailable::NoRoom)]);
    // a frame the default says nothing for: no room
    show(&d, frame_sized(9, &released, false, 1920, 1080));
    assert!(news(&d).is_empty());
    assert!(matches!(
        d.tap(),
        Err(TapRefused::Unavailable(TapUnavailable::NoRoom))
    ));
    show(&d, decoded(&released, Holdable::Yes));
    assert!(matches!(news(&d).as_slice(), [TapNews::Picture { .. }]));
}

#[test]
fn an_hdr_stream_is_described_by_its_own_metadata() {
    let (d, _s) = open();
    d.gpu_lend().unwrap();
    d.tap_set(true);
    let md = HdrMetadata::new(
        Dynamic::Hdr10,
        None,
        Some(&ContentLight {
            max_cll: 1000,
            max_fall: 400,
        }),
    );
    d.set_video_colour(Some(VideoColour {
        tags: ColourTags {
            primaries: Primaries::Bt2020,
            transfer: Transfer::Pq,
            matrix: Matrix::Bt2020Ncl,
            range: Range::Limited,
        },
        hdr: md,
    }));
    let released = Arc::new(AtomicUsize::new(0));
    let (read, _write) = std::io::pipe().unwrap();
    let fd: OwnedFd = read.into();
    // an SDR output (HDR refused, say): the tap still says PQ, the stream's
    d.set_output(&sdr_1080p24(), None).unwrap();
    d.set_driven(true);
    show(
        &d,
        Box::new(Decoded {
            inner: frame(fd.as_raw_fd(), &released, true),
            holdable: Holdable::Yes,
            _fd: fd,
        }),
    );
    let t = d.tap().unwrap();
    assert_eq!(t.format, formats::P030);
    assert_eq!(t.colour.transfer, Transfer::Pq);
    assert_eq!(t.colour.matrix, Matrix::Bt2020Ncl);
    assert_eq!(t.hdr, md);
    // the file ends: its colour is forgotten with its frames
    d.clear_video().unwrap();
    show(&d, decoded(&released, Holdable::Yes));
    assert!(d.tap().unwrap().hdr.is_none());
}
