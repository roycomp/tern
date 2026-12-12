// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The display logic on the fake Pi: what each commit carries, in which order, and when frames
//! and framebuffers are let go.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tern_core::hdr::{ContentLight, HdrMetadata};
use tern_core::mode::ModeTiming;
use tern_core::settings::{IdleVblank, VideoPlane};
use tern_core::status::Dynamic;

use crate::device::*;
use crate::display::*;
use crate::fake::{CONNECTOR, CRTC, FakeDevice, FakeState, OVERLAY, PRIMARY, prop};
use crate::formats;

fn cea(w: u16, h: u16, clock: u32, htotal: u16, vtotal: u16) -> ModeTiming {
    ModeTiming {
        clock_khz: clock,
        hdisplay: w,
        hsync_start: w + 88,
        hsync_end: w + 176,
        htotal,
        vdisplay: h,
        vsync_start: h + 8,
        vsync_end: h + 18,
        vtotal,
        vrefresh: 0,
        type_: 0x48,
        name: format!("{w}x{h}"),
        ..Default::default()
    }
}

fn modes() -> Vec<ModeTiming> {
    vec![
        cea(3840, 2160, 594000, 4400, 2250), // 60
        cea(3840, 2160, 296703, 5500, 2250), // 23.976
        cea(1920, 1080, 148500, 2200, 1125), // 60
    ]
}

fn config() -> DisplayConfig {
    DisplayConfig {
        connector: "HDMI-A-1".into(),
        video_plane: VideoPlane::Primary,
        ui_size: (64, 36),
        sdr_colorspace: "Default".into(),
        sdr_max_bpc: 8,
        idle_vblank: IdleVblank::Sequence,
        trace: false,
    }
}

fn open() -> (Display, Arc<Mutex<FakeState>>) {
    let (dev, state) = FakeDevice::pi5(modes(), 0, None);
    (
        Display::with_device(Box::new(dev), config()).unwrap(),
        state,
    )
}

/// A frame from a fake decoder: counts its releases.
struct Frame {
    desc: PrimeDesc,
    released: Arc<AtomicUsize>,
}

impl PrimeFrame for Frame {
    fn desc(&self) -> &PrimeDesc {
        &self.desc
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        self.released.fetch_add(1, Ordering::SeqCst);
    }
}

fn frame(fd: i32, released: &Arc<AtomicUsize>, ten_bit: bool) -> Box<dyn PrimeFrame> {
    let col = if ten_bit { 2192 } else { 1088 };
    Box::new(Frame {
        desc: PrimeDesc {
            objects: vec![PrimeObject {
                fd,
                size: 16_000_000,
                modifier: formats::sand128_col_height(col),
            }],
            format: if ten_bit {
                formats::P030
            } else {
                formats::NV12
            },
            planes: vec![
                PrimePlane {
                    object: 0,
                    offset: 0,
                    pitch: 3840,
                },
                PrimePlane {
                    object: 0,
                    offset: col as u32 * 128,
                    pitch: 3840,
                },
            ],
            width: 3840,
            height: 2160,
            crop_left: 0,
            crop_top: 0,
            sar: (1, 1),
            encoding: if ten_bit {
                ColorEncoding::Bt2020
            } else {
                ColorEncoding::Bt709
            },
            range: ColorRange::Limited,
        },
        released: released.clone(),
    })
}

fn st(s: &Arc<Mutex<FakeState>>) -> std::sync::MutexGuard<'_, FakeState> {
    s.lock().unwrap()
}

fn value(commit: &[(u32, u32, u64)], obj: u32, p: u32) -> Option<u64> {
    commit
        .iter()
        .find(|(o, q, _)| *o == obj && *q == p)
        .map(|t| t.2)
}

#[test]
fn finds_the_pi_layout() {
    let (d, _) = open();
    assert_eq!(d.ui_mode_index(), 0);
    assert_eq!(d.modes().len(), 3);
    let info = d.info();
    assert_eq!(
        (info.width, info.height, info.refresh_millihertz),
        (3840, 2160, 60000)
    );
    assert_eq!(info.dynamic, Dynamic::Sdr);
    assert_eq!(info.max_bpc, 8);
    assert_eq!(info.colorspace, "Default");
    assert!(d.has_hdr_property());
    assert_eq!(d.ui_transfer(), UiTransfer::Sdr);
    assert!(d.video_plane_supports(formats::P030, formats::sand128_col_height(2192)));
}

#[test]
fn a_missing_connector_is_an_error_not_a_panic() {
    let (dev, _) = FakeDevice::pi5(modes(), 0, None);
    let cfg = DisplayConfig {
        connector: "HDMI-A-2".into(),
        ..config()
    };
    match Display::with_device(Box::new(dev), cfg) {
        Err(DisplayError::NoConnector { found, .. }) => {
            assert_eq!(found, vec!["HDMI-A-1".to_string()])
        }
        _ => panic!("expected NoConnector"),
    }
    let (dev, _) = FakeDevice::pi5(Vec::new(), 0, None);
    assert!(matches!(
        Display::with_device(Box::new(dev), config()),
        Err(DisplayError::Unsupported(_))
    ));
}

fn hdr10_request() -> OutputRequest {
    let md = HdrMetadata::new(
        Dynamic::Hdr10,
        None,
        Some(&ContentLight {
            max_cll: 1000,
            max_fall: 400,
        }),
    )
    .unwrap();
    OutputRequest {
        mode: modes()[1].clone(),
        dynamic: Dynamic::Hdr10,
        hdr: Some(md),
        max_bpc: 12,
        colorspace: "BT2020_RGB".into(),
    }
}

#[test]
fn hdr_modeset_carries_everything_in_one_tested_commit() {
    let (d, s) = open();
    let released = Arc::new(AtomicUsize::new(0));
    let out = d
        .set_output(&hdr10_request(), Some(frame(11, &released, true)))
        .unwrap();
    assert_eq!(out.dynamic, Dynamic::Hdr10);
    assert_eq!(out.max_bpc, Some(12));
    assert_eq!(out.colorspace.as_deref(), Some("BT2020_RGB"));
    let state = st(&s);
    let n = state.commits.len();
    let (test, test_flags) = &state.commits[n - 2];
    let (real, real_flags) = &state.commits[n - 1];
    assert_eq!(*test_flags, ATOMIC_TEST_ONLY | ATOMIC_ALLOW_MODESET);
    assert_eq!(*real_flags, ATOMIC_ALLOW_MODESET | PAGE_FLIP_EVENT);
    assert_eq!(test, real);
    assert_eq!(
        value(real, CONNECTOR, prop::CONN_CRTC_ID),
        Some(u64::from(CRTC))
    );
    assert_eq!(value(real, CONNECTOR, prop::COLORSPACE), Some(9));
    assert_eq!(value(real, CONNECTOR, prop::MAX_BPC), Some(12));
    let hdr_blob = value(real, CONNECTOR, prop::HDR_OUTPUT_METADATA).unwrap() as u32;
    assert_eq!(
        state.blobs[&hdr_blob],
        hdr10_request().hdr.unwrap().to_blob().to_vec()
    );
    let mode_blob = value(real, CRTC, prop::MODE_ID).unwrap() as u32;
    assert_eq!(
        state.blobs[&mode_blob],
        modeinfo_bytes(&modes()[1]).to_vec()
    );
    assert_eq!(value(real, CRTC, prop::ACTIVE), Some(1));
    let base = prop::PRIMARY_BASE;
    assert!(value(real, PRIMARY, base + prop::FB_ID).unwrap() > 0);
    assert_eq!(value(real, PRIMARY, base + prop::COLOR_ENCODING), Some(2));
    assert_eq!(value(real, PRIMARY, base + prop::COLOR_RANGE), Some(0));
    assert_eq!(value(real, PRIMARY, base + prop::SRC_W), Some(3840 << 16));
    assert_eq!(value(real, PRIMARY, base + prop::CRTC_W), Some(3840));
    // the UI plane is off (no UI yet)
    assert_eq!(
        value(real, OVERLAY, prop::OVERLAY_BASE + prop::FB_ID),
        Some(0)
    );
    drop(state);
    assert_eq!(d.ui_transfer(), UiTransfer::Pq);
    assert_eq!(d.info().refresh_millihertz, 23976);
}

#[test]
fn restore_goes_back_to_sdr_in_the_ui_mode_and_releases_frames() {
    let (d, s) = open();
    let released = Arc::new(AtomicUsize::new(0));
    d.set_output(&hdr10_request(), Some(frame(11, &released, true)))
        .unwrap();
    let first_blobs: Vec<u32> = st(&s).blobs.keys().copied().collect();
    d.restore_ui().unwrap();
    let state = st(&s);
    let (real, flags) = state.commits.last().unwrap();
    assert_eq!(*flags, ATOMIC_ALLOW_MODESET | PAGE_FLIP_EVENT);
    assert_eq!(value(real, CONNECTOR, prop::COLORSPACE), Some(0));
    assert_eq!(value(real, CONNECTOR, prop::MAX_BPC), Some(8));
    assert_eq!(value(real, CONNECTOR, prop::HDR_OUTPUT_METADATA), Some(0));
    let mode_blob = value(real, CRTC, prop::MODE_ID).unwrap() as u32;
    assert_eq!(
        state.blobs[&mode_blob],
        modeinfo_bytes(&modes()[0]).to_vec()
    );
    assert_eq!(
        value(real, PRIMARY, prop::PRIMARY_BASE + prop::FB_ID),
        Some(0)
    );
    // the previous file's blobs are gone, its framebuffer too
    for b in first_blobs {
        assert!(state.destroyed_blobs.contains(&b), "blob {b} kept");
    }
    assert_eq!(state.removed_fbs.len(), 1);
    drop(state);
    assert_eq!(released.load(Ordering::SeqCst), 1);
    assert_eq!(d.info().dynamic, Dynamic::Sdr);
}

#[test]
fn a_refused_modeset_changes_nothing() {
    let (d, s) = open();
    st(&s).refuse_hdr = true;
    let released = Arc::new(AtomicUsize::new(0));
    let err = d
        .set_output(&hdr10_request(), Some(frame(11, &released, true)))
        .unwrap_err();
    assert!(matches!(
        err,
        DisplayError::Rejected("modeset (TEST_ONLY)", _)
    ));
    assert_eq!(d.info().dynamic, Dynamic::Sdr);
    assert_eq!(d.info().refresh_millihertz, 60000);
    let state = st(&s);
    // both blobs made for it were destroyed, and the frame went back
    assert_eq!(state.destroyed_blobs.len(), 2);
    drop(state);
    assert_eq!(released.load(Ordering::SeqCst), 1);
}

#[test]
fn frames_stay_until_the_next_flip_completes() {
    let (d, s) = open();
    let released = Arc::new(AtomicUsize::new(0));
    let sdr = OutputRequest {
        mode: modes()[1].clone(),
        dynamic: Dynamic::Sdr,
        hdr: None,
        max_bpc: 8,
        colorspace: "Default".into(),
    };
    d.set_output(&sdr, Some(frame(1, &released, false)))
        .unwrap();
    let ev = d.wait_event(Duration::from_millis(100)).unwrap().unwrap();
    assert!(ev.flip && ev.new_frame);
    assert_eq!(released.load(Ordering::SeqCst), 0);
    // B goes up; A stays referenced until B's flip
    assert!(d.present(frame(2, &released, false)).unwrap().is_none());
    // C is given back while B waits for its flip
    let c = d.present(frame(3, &released, false)).unwrap();
    assert!(c.is_some());
    drop(c);
    assert_eq!(released.load(Ordering::SeqCst), 1); // the refused C
    let ev2 = d.wait_event(Duration::from_millis(100)).unwrap().unwrap();
    assert_eq!(ev2.sequence, ev.sequence + 1);
    assert_eq!(ev2.time_us - ev.time_us, modes()[1].period_us());
    assert_eq!(released.load(Ordering::SeqCst), 2); // A now
    // the same buffer again: no new import
    assert!(d.present(frame(1, &released, false)).unwrap().is_none());
    d.wait_event(Duration::from_millis(100)).unwrap().unwrap();
    assert_eq!(st(&s).imports, 2);
    let (imports, hits, _, _) = d.stats();
    assert_eq!((imports, hits), (2, 1));
    // a refresh without a frame asks for a vblank event
    d.idle_refresh().unwrap();
    let ev3 = d.wait_event(Duration::from_millis(100)).unwrap().unwrap();
    assert!(!ev3.flip && !ev3.new_frame);
    // nothing outstanding: wait_event returns at once
    assert_eq!(d.wait_event(Duration::from_millis(100)).unwrap(), None);
    // the per-frame commits are non-blocking with an event, and carry no modeset
    let state = st(&s);
    let (_, flags) = &state.commits[state.commits.len() - 1];
    assert_eq!(*flags, ATOMIC_NONBLOCK | PAGE_FLIP_EVENT);
}

#[test]
fn the_ui_goes_up_alone_when_idle_and_with_the_frame_when_driven() {
    let (d, s) = open();
    let mut ui = d.ui_surface().unwrap();
    assert_eq!((ui.width(), ui.height(), ui.stride()), (64, 36, 256));
    ui.pixels()[0] = 0xff;
    d.submit_ui(ui).unwrap();
    {
        let state = st(&s);
        let (c, flags) = state.commits.last().unwrap();
        assert_eq!(*flags, 0); // blocking, no event
        let ob = prop::OVERLAY_BASE;
        assert!(value(c, OVERLAY, ob + prop::FB_ID).unwrap() > 0);
        assert_eq!(value(c, OVERLAY, ob + prop::CRTC_W), Some(3840));
        assert_eq!(value(c, OVERLAY, ob + prop::BLEND), Some(1)); // Pre-multiplied
        assert_eq!(value(c, OVERLAY, ob + prop::ZPOS), Some(1));
        assert_eq!(value(c, OVERLAY, ob + prop::ALPHA), Some(0xffff));
    }
    // a second and third buffer can be drawn while the first is on screen
    let a = d.ui_surface().unwrap();
    let b = d.ui_surface().unwrap();
    assert!(d.ui_surface().is_none());
    drop(a);
    drop(b);
    // driven: the UI waits for the presenter's commit
    d.set_driven(true);
    let n = st(&s).commits.len();
    let ui = d.ui_surface().unwrap();
    d.submit_ui(ui).unwrap();
    assert_eq!(st(&s).commits.len(), n);
    let released = Arc::new(AtomicUsize::new(0));
    let sdr = OutputRequest {
        mode: modes()[0].clone(),
        dynamic: Dynamic::Sdr,
        hdr: None,
        max_bpc: 8,
        colorspace: "Default".into(),
    };
    d.set_output(&sdr, Some(frame(1, &released, false)))
        .unwrap();
    d.wait_event(Duration::from_millis(100)).unwrap();
    // the modeset carried the UI; now hide it with the next frame
    d.hide_ui().unwrap();
    assert!(d.present(frame(2, &released, false)).unwrap().is_none());
    let state = st(&s);
    let (c, _) = state.commits.last().unwrap();
    assert_eq!(value(c, OVERLAY, prop::OVERLAY_BASE + prop::FB_ID), Some(0));
    assert!(value(c, PRIMARY, prop::PRIMARY_BASE + prop::FB_ID).unwrap() > 0);
}

#[test]
fn open_takes_over_planes_left_by_the_console() {
    // `Display::open` needs a real device; `with_device` + the same take-over path through
    // restore: the console's primary plane is turned off in an SDR modeset
    let (d, s) = open();
    d.restore_ui().unwrap();
    let state = st(&s);
    // the UI mode is unchanged and SDR: no modeset needed, the video plane goes off
    let (c, flags) = state.commits.last().unwrap();
    assert_eq!(*flags, 0);
    assert_eq!(value(c, PRIMARY, prop::PRIMARY_BASE + prop::FB_ID), Some(0));
}

#[test]
fn a_late_event_of_a_request_given_up_on_completes_nothing() {
    let (d, _s) = open();
    let released = Arc::new(AtomicUsize::new(0));
    let sdr = OutputRequest {
        mode: modes()[1].clone(),
        dynamic: Dynamic::Sdr,
        hdr: None,
        max_bpc: 8,
        colorspace: "Default".into(),
    };
    d.set_output(&sdr, Some(frame(1, &released, false)))
        .unwrap();
    let first = d.wait_event(Duration::from_millis(100)).unwrap().unwrap();
    // a vblank request whose event doesn't come for over a second is given up on
    d.idle_refresh().unwrap();
    std::thread::sleep(Duration::from_millis(1100));
    d.idle_refresh().unwrap();
    // the old request's event comes first: it isn't the new one's
    assert_eq!(d.wait_event(Duration::from_millis(100)).unwrap(), None);
    let ev = d.wait_event(Duration::from_millis(100)).unwrap().unwrap();
    assert_eq!(
        ev.sequence,
        first.sequence + 2,
        "the new request's own vblank"
    );
    assert_eq!(released.load(Ordering::SeqCst), 0, "the frame stays up");
}
