// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The output kept between two files ([`Display::hold_output`]): what goes off, what stays,
//! when the next file needs a modeset, and what gives the output up.

use super::*;

/// A display with an HDR film at 2160p23.976 just ended and its output held, and the count of
/// frames released.
fn held() -> (Display, Arc<Mutex<FakeState>>, Arc<AtomicUsize>) {
    let (d, s) = open_tv(None);
    d.take_over().unwrap();
    let released = Arc::new(AtomicUsize::new(0));
    d.set_output(&film(), Some(frame(11, &released, true)))
        .unwrap();
    d.hold_output().unwrap();
    (d, s, released)
}

fn film() -> OutputRequest {
    hdr10_request_on(&tv_modes()[2])
}

/// The last commit and its flags.
fn last(s: &Arc<Mutex<FakeState>>) -> crate::fake::Commit {
    st(s).commits.last().cloned().unwrap()
}

/// Every commit since `from` that changes the output or takes the right to: modesets, tests
/// of them, the CRTC off.
fn output_commits(s: &Arc<Mutex<FakeState>>, from: usize) -> usize {
    st(s).commits[from..]
        .iter()
        .filter(|(_, f)| *f & ATOMIC_ALLOW_MODESET != 0)
        .count()
}

fn commits(s: &Arc<Mutex<FakeState>>) -> usize {
    st(s).commits.len()
}

#[test]
fn holding_takes_the_plane_off_and_keeps_the_output() {
    let (d, s) = open_tv(None);
    d.take_over().unwrap();
    // nothing to hold without a file
    assert!(matches!(d.hold_output(), Err(DisplayError::Unsupported(_))));
    assert!(!d.output_held());
    let released = Arc::new(AtomicUsize::new(0));
    let out = d
        .set_output(&film(), Some(frame(11, &released, true)))
        .unwrap();
    assert!(d.present(frame(12, &released, true)).unwrap().is_none());
    let from = commits(&s);
    d.hold_output().unwrap();
    assert!(d.output_held());
    assert_eq!(d.output(), out);
    assert_eq!(d.ui_transfer(), UiTransfer::Pq);
    assert_eq!(output_commits(&s, from), 0);
    let (c, flags) = last(&s);
    assert_eq!(flags, 0, "blocking: off the screen when it returns");
    assert_eq!(
        value(&c, PRIMARY, prop::PRIMARY_BASE + prop::FB_ID),
        Some(0)
    );
    // the decoder's memory is free: every frame and framebuffer let go
    assert_eq!(released.load(Ordering::SeqCst), 2);
    {
        let state = st(&s);
        assert_eq!(state.fbs.len(), 2);
        assert_eq!(state.removed_fbs.len(), 2);
    }
    // the way back: one modeset
    let from = commits(&s);
    d.restore_ui().unwrap();
    assert!(!d.output_held());
    assert_eq!(output_commits(&s, from), 2, "tested, then made");
    assert_eq!(d.output().mode, tv_modes()[0]);
    assert_eq!(d.output().dynamic, Dynamic::Sdr);
}

/// The next file asks for the same output with a picture of another size and other colours:
/// its first frame goes up in a plain commit, its plane set up in full.
#[test]
fn the_same_output_is_taken_without_a_modeset() {
    let (d, s, released) = held();
    let kept = d.output();
    let from = commits(&s);
    let out = d
        .set_output(&film(), Some(frame_sized(21, &released, false, 1920, 800)))
        .unwrap();
    assert_eq!(out, kept);
    assert!(!d.output_held());
    assert_eq!(commits(&s), from + 1);
    let (c, flags) = last(&s);
    assert_eq!(flags, PAGE_FLIP_EVENT);
    assert_eq!(value(&c, CRTC, prop::MODE_ID), None);
    assert!(c.iter().all(|(obj, ..)| *obj != CONNECTOR));
    let p = |name: u32| value(&c, PRIMARY, prop::PRIMARY_BASE + name);
    assert!(p(prop::FB_ID).unwrap() > 0);
    assert_eq!(p(prop::CRTC_ID), Some(u64::from(CRTC)));
    assert_eq!(p(prop::SRC_W), Some(1920 << 16));
    assert_eq!(p(prop::SRC_H), Some(800 << 16));
    // letterboxed on 2160p for its own shape
    assert_eq!(
        [
            p(prop::CRTC_X),
            p(prop::CRTC_Y),
            p(prop::CRTC_W),
            p(prop::CRTC_H)
        ],
        [Some(0), Some(280), Some(3840), Some(1600)]
    );
    assert_eq!(p(prop::COLOR_ENCODING), Some(1), "BT.709, not the film's");
    assert_eq!(p(prop::COLOR_RANGE), Some(0));
    // its flip comes as a modeset's would, and it is a file playing like any other
    let flip = d.wait_event(Duration::from_millis(100)).unwrap().unwrap();
    assert!(flip.flip && flip.new_frame);
    assert_eq!(d.edid_recheck(), None);
    let from = commits(&s);
    d.restore_ui().unwrap();
    assert_eq!(output_commits(&s, from), 2);
    assert_eq!(d.output().mode, tv_modes()[0]);
    assert_eq!(released.load(Ordering::SeqCst), 2);
}

#[test]
fn a_different_output_takes_one_modeset() {
    let released = Arc::new(AtomicUsize::new(0));
    let sdr = OutputRequest {
        dynamic: Dynamic::Sdr,
        hdr: None,
        max_bpc: 8,
        colorspace: "Default".into(),
        ..film()
    };
    let deep = OutputRequest {
        max_bpc: 10,
        ..film()
    };
    let hd = hdr10_request_on(&tv_modes()[3]);
    for req in [sdr, deep, hd] {
        let (d, s, _) = held();
        let from = commits(&s);
        d.set_output(&req, Some(frame(21, &released, true)))
            .unwrap();
        assert_eq!(commits(&s), from + 2, "tested, then made: {req:?}");
        assert_eq!(
            last(&s).1,
            ATOMIC_ALLOW_MODESET | PAGE_FLIP_EVENT,
            "{req:?}"
        );
        assert_eq!(d.output().mode, req.mode);
        assert!(!d.output_held());
    }
}

/// Only the HDR metadata differs (two episodes with their own MaxCLL): vc4 would take the
/// commit and go on sending the last file's, so the CRTC goes off and on for it, once.
#[test]
fn new_hdr_metadata_alone_lights_the_output_again() {
    let (d, s, released) = held();
    let light = ContentLight {
        max_cll: 600,
        max_fall: 120,
    };
    let next = OutputRequest {
        hdr: HdrMetadata::new(Dynamic::Hdr10, None, Some(&light)),
        ..film()
    };
    assert_ne!(next.hdr, film().hdr);
    // refused as tested: nothing went dark, and the output is still held
    st(&s).refuse_hdr = true;
    let from = commits(&s);
    assert!(d.set_output(&next, None).is_err());
    assert!(d.output_held());
    assert_eq!(commits(&s), from + 1);
    assert_eq!(value(&last(&s).0, CRTC, prop::ACTIVE), Some(1));
    st(&s).refuse_hdr = false;

    let from = commits(&s);
    d.set_output(&next, Some(frame(21, &released, true)))
        .unwrap();
    let state = st(&s);
    let active: Vec<(u32, Option<u64>)> = state.commits[from..]
        .iter()
        .map(|(c, f)| (*f, value(c, CRTC, prop::ACTIVE)))
        .collect();
    assert_eq!(
        active,
        [
            (ATOMIC_TEST_ONLY | ATOMIC_ALLOW_MODESET, Some(1)),
            (ATOMIC_ALLOW_MODESET, Some(0)),
            (ATOMIC_ALLOW_MODESET | PAGE_FLIP_EVENT, Some(1)),
        ]
    );
    let (c, _) = state.commits.last().unwrap();
    let blob = value(c, CONNECTOR, prop::HDR_OUTPUT_METADATA).unwrap() as u32;
    assert_eq!(state.blobs[&blob], next.hdr.unwrap().to_blob().to_vec());
    drop(state);
    assert_eq!(d.output().hdr, next.hdr);
}

/// A file in the UI's own output: held and given back without a commit of its own.
#[test]
fn an_output_like_the_ui_s_needs_nothing_to_go_back() {
    let (d, s) = open();
    let released = Arc::new(AtomicUsize::new(0));
    let req = OutputRequest {
        mode: modes()[0].clone(),
        ..sdr_1080p24()
    };
    d.set_output(&req, Some(frame(1, &released, false)))
        .unwrap();
    d.hold_output().unwrap();
    let from = commits(&s);
    d.restore_ui().unwrap();
    assert_eq!(commits(&s), from);
    assert!(!d.output_held());
}

/// No file plays while an output is held: a new sink gets its UI mode at once, and a switch
/// the kernel refuses leaves the output held, for the player to restore.
#[test]
fn a_new_sink_ends_the_hold() {
    let (d, s, _) = held();
    // the same sink again: nothing to do
    assert_eq!(d.hotplug().unwrap(), Hotplug::Unchanged);
    assert!(d.output_held());
    st(&s).sink = sink(Connection::Connected, tv_modes(), Some(edid(2)));
    st(&s).fail_commits = 1;
    assert!(d.hotplug().is_err());
    assert!(d.output_held());
    assert_eq!(d.output().mode, tv_modes()[2]);

    let from = commits(&s);
    assert_eq!(
        d.hotplug().unwrap(),
        Hotplug::NewSink {
            ui: tv_modes()[0].clone(),
            switched: true
        }
    );
    assert!(!d.output_held());
    assert_eq!(output_commits(&s, from), 2);
    assert_eq!(d.output().mode, tv_modes()[0]);
    assert_eq!(d.output().dynamic, Dynamic::Sdr);
    // the player's own restore then finds nothing to set
    let from = commits(&s);
    d.restore_ui().unwrap();
    assert_eq!(output_commits(&s, from), 0);

    // the UI mode's own timing, but held in HDR: that is a switch too
    let (d, s) = open_tv(None);
    d.take_over().unwrap();
    d.set_output(&hdr10_request_on(&tv_modes()[0]), None)
        .unwrap();
    d.hold_output().unwrap();
    st(&s).sink = sink(Connection::Connected, tv_modes(), Some(edid(2)));
    assert!(matches!(
        d.hotplug().unwrap(),
        Hotplug::NewSink { switched: true, .. }
    ));
    assert_eq!(d.output().dynamic, Dynamic::Sdr);
    assert!(!d.output_held());
}

#[test]
fn another_ui_mode_ends_the_hold() {
    let (d, s, _) = held();
    let p4k = key_of(&tv_modes()[1]);
    let from = commits(&s);
    assert_eq!(d.set_ui_mode(Some(p4k)), Some(UiModeOutcome::Applied(p4k)));
    assert_eq!(output_commits(&s, from), 2);
    assert_eq!(d.output().mode, tv_modes()[1]);
    assert_eq!(d.output().dynamic, Dynamic::Sdr);
    assert!(!d.output_held());

    // refused: the output is still held, and goes back to the mode the UI had
    let (d, s, _) = held();
    st(&s).refuse_modes.push((3840, 2160, 594000));
    assert!(matches!(
        d.set_ui_mode(Some(p4k)),
        Some(UiModeOutcome::Refused { .. })
    ));
    assert!(d.output_held());
    d.restore_ui().unwrap();
    assert_eq!(d.output().mode, tv_modes()[0]);
    assert_eq!(d.output().dynamic, Dynamic::Sdr);
}

/// The last file's subtitle goes with it, and the UI drawn meanwhile stays through the next
/// file's first commit.
#[test]
fn the_subtitle_goes_and_the_ui_stays() {
    let (d, s) = open_tv(None);
    d.take_over().unwrap();
    let released = Arc::new(AtomicUsize::new(0));
    d.set_output(&film(), Some(frame(11, &released, true)))
        .unwrap();
    let image = SubImage {
        canvas: Canvas::Track { w: 1920, h: 1080 },
        rect: Rect {
            x: 100,
            y: 900,
            w: 40,
            h: 10,
        },
        pixels: vec![0xffff_ffff; 400],
    };
    let sub = d.subtitle_buffer(&image).unwrap().unwrap();
    d.show_subtitle(Some(sub)).unwrap();
    assert!(d.subtitle_shown().is_some());
    d.hold_output().unwrap();
    assert!(d.subtitle_shown().is_none());
    let o2 = prop::OVERLAY2_BASE;
    assert_eq!(made(&s, OVERLAY2, o2 + prop::FB_ID), Some(0));
    let ui = d.ui_surface().unwrap();
    d.submit_ui(ui).unwrap();
    let shown = made(&s, OVERLAY, prop::OVERLAY_BASE + prop::FB_ID);
    assert!(shown.is_some_and(|fb| fb > 0));
    d.set_output(&film(), Some(frame(12, &released, true)))
        .unwrap();
    assert_eq!(made(&s, OVERLAY, prop::OVERLAY_BASE + prop::FB_ID), shown);
    assert_eq!(made(&s, OVERLAY2, o2 + prop::FB_ID), Some(0));
}
