// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The display logic on the fake Pi: what each commit carries, in which order, and when frames
//! and framebuffers are let go.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tern_core::hdr::{ContentLight, HdrMetadata};
use tern_core::mode::{ModeKey, ModeTiming, UiModeOutcome};
use tern_core::settings::{IdleVblank, VideoPlane};
use tern_core::status::Dynamic;

use crate::device::*;
use crate::display::*;
use crate::fake::{CONNECTOR, CRTC, FakeDevice, FakeState, OVERLAY, OVERLAY2, PRIMARY, prop};
use crate::formats;
use tern_core::mode::Rect;
use tern_core::subtitle::{Canvas, SubImage};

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
        ui_mode: None,
        sdr_colorspace: "Default".into(),
        sdr_max_bpc: 8,
        idle_vblank: IdleVblank::Sequence,
        trace: false,
        edid_recheck: Duration::from_millis(5000),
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
    frame_sized(fd, released, ten_bit, 3840, 2160)
}

fn frame_sized(
    fd: i32,
    released: &Arc<AtomicUsize>,
    ten_bit: bool,
    width: u32,
    height: u32,
) -> Box<dyn PrimeFrame> {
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
            width,
            height,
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

/// A 1080p film on a TV whose UI mode is 2160p60 (resolution matching): HDR10 at
/// 1080p23.976, the scope picture letterboxed 1:1, the 1080p UI buffer unscaled, and the
/// UI mode back after it.
#[test]
fn a_1080p_mode_from_a_2160p_ui_fits_both_planes_and_goes_back() {
    // the UI drawn at 1080p, as tern-shell's default TERN_UI_SIZE
    let (dev, s) = FakeDevice::pi5(modes(), 0, None);
    let cfg = DisplayConfig {
        ui_size: (1920, 1080),
        ..config()
    };
    let d = Display::with_device(Box::new(dev), cfg).unwrap();
    d.submit_ui(d.ui_surface().unwrap()).unwrap();
    let released = Arc::new(AtomicUsize::new(0));
    let m1080 = cea(1920, 1080, 74176, 2750, 1125);
    let req = OutputRequest {
        mode: m1080.clone(),
        ..hdr10_request()
    };
    let out = d
        .set_output(&req, Some(frame_sized(11, &released, true, 1920, 800)))
        .unwrap();
    assert_eq!((out.mode.hdisplay, out.mode.vdisplay), (1920, 1080));
    assert_eq!(out.dynamic, Dynamic::Hdr10);
    {
        let state = st(&s);
        let (real, _) = state.commits.last().unwrap();
        let mode_blob = value(real, CRTC, prop::MODE_ID).unwrap() as u32;
        assert_eq!(state.blobs[&mode_blob], modeinfo_bytes(&m1080).to_vec());
        assert!(value(real, CONNECTOR, prop::HDR_OUTPUT_METADATA).unwrap() > 0);
        assert_eq!(value(real, CONNECTOR, prop::MAX_BPC), Some(12));
        let v = prop::PRIMARY_BASE;
        assert_eq!(value(real, PRIMARY, v + prop::SRC_W), Some(1920 << 16));
        assert_eq!(value(real, PRIMARY, v + prop::SRC_H), Some(800 << 16));
        assert_eq!(value(real, PRIMARY, v + prop::CRTC_X), Some(0));
        assert_eq!(value(real, PRIMARY, v + prop::CRTC_Y), Some(140));
        assert_eq!(value(real, PRIMARY, v + prop::CRTC_W), Some(1920));
        assert_eq!(value(real, PRIMARY, v + prop::CRTC_H), Some(800));
        let o = prop::OVERLAY_BASE;
        assert!(value(real, OVERLAY, o + prop::FB_ID).unwrap() > 0);
        assert_eq!(value(real, OVERLAY, o + prop::CRTC_W), Some(1920));
        assert_eq!(value(real, OVERLAY, o + prop::CRTC_H), Some(1080));
    }
    let info = d.info();
    assert_eq!(
        (info.width, info.height, info.refresh_millihertz),
        (1920, 1080, 23976)
    );
    assert_eq!(d.ui_transfer(), UiTransfer::Pq);
    d.wait_event(Duration::from_millis(100)).unwrap();
    d.restore_ui().unwrap();
    let state = st(&s);
    let (real, _) = state.commits.last().unwrap();
    let mode_blob = value(real, CRTC, prop::MODE_ID).unwrap() as u32;
    assert_eq!(
        state.blobs[&mode_blob],
        modeinfo_bytes(&modes()[0]).to_vec()
    );
    assert_eq!(value(real, CONNECTOR, prop::HDR_OUTPUT_METADATA), Some(0));
    // the UI buffer scaled to 2160p again
    let o = prop::OVERLAY_BASE;
    assert_eq!(value(real, OVERLAY, o + prop::CRTC_W), Some(3840));
    assert_eq!(value(real, OVERLAY, o + prop::CRTC_H), Some(2160));
    drop(state);
    assert_eq!(d.info().width, 3840);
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
        // video 0, subtitles 1, the UI on top
        assert_eq!(value(c, OVERLAY, ob + prop::ZPOS), Some(2));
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

// --- hot-plug: the TV coming on, going to standby, another sink ---

/// What the kernel lists without an EDID (drm_add_modes_noedid up to 1024x768), the first
/// running, as on the Pi after a boot with the TV in standby.
fn no_edid_modes() -> Vec<ModeTiming> {
    let m = |w, h, clock, htotal, vtotal| ModeTiming {
        type_: 0x40,
        ..cea(w, h, clock, htotal, vtotal)
    };
    vec![
        m(1024, 768, 65000, 1344, 806),
        m(800, 600, 40000, 1056, 628),
        m(848, 480, 33750, 1088, 517),
        m(640, 480, 25175, 800, 525),
    ]
}

/// A 4K TV's modes, its preferred 2160p60 not first (as the kernel may sort them).
fn tv_modes() -> Vec<ModeTiming> {
    let plain = |m: ModeTiming| ModeTiming { type_: 0x40, ..m };
    vec![
        plain(cea(1920, 1080, 148500, 2200, 1125)),
        cea(3840, 2160, 594000, 4400, 2250),
        plain(cea(3840, 2160, 296703, 5500, 2250)),
        plain(cea(1920, 1080, 74176, 2750, 1125)),
    ]
}

/// An EDID's first block: the header and a byte telling one sink from another.
fn edid(which: u8) -> Vec<u8> {
    let mut e = vec![0u8; 128];
    e[..8].copy_from_slice(&[0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0]);
    e[12] = which;
    e
}

fn sink(
    connection: Connection,
    modes: Vec<ModeTiming>,
    edid: Option<Vec<u8>>,
) -> crate::fake::FakeSink {
    crate::fake::FakeSink {
        connection,
        modes,
        edid,
    }
}

/// Looks on the DDC bus and connector probes made.
fn looks(s: &Arc<Mutex<FakeState>>) -> (u32, u32) {
    let state = st(s);
    (state.ddc_checks, state.probes)
}

/// The mode the last modeset set, and how many modesets there were.
fn modesets(s: &Arc<Mutex<FakeState>>) -> (Option<Vec<u8>>, usize) {
    let state = st(s);
    let sets: Vec<u64> = state
        .commits
        .iter()
        .filter(|(_, f)| *f & ATOMIC_TEST_ONLY == 0)
        .filter_map(|(c, _)| value(c, CRTC, prop::MODE_ID))
        .collect();
    let last = sets
        .last()
        .and_then(|b| state.blobs.get(&(*b as u32)).cloned());
    (last, sets.len())
}

#[test]
fn the_tv_waking_brings_its_modes_and_the_list_goes_to_auto_s_mode() {
    // a boot with the TV in standby: no EDID, the kernel's 1024x768 running
    let (dev, s) = FakeDevice::pi5(no_edid_modes(), 0, None);
    let d = Display::with_device(Box::new(dev), config()).unwrap();
    assert_eq!(d.output().mode, no_edid_modes()[0]);
    // the list on the UI plane, scaled into 1024x768
    let ui = d.ui_surface().unwrap();
    d.submit_ui(ui).unwrap();
    let ob = prop::OVERLAY_BASE;
    let fitted = |s: &Arc<Mutex<FakeState>>| {
        let state = st(s);
        let w = state.last_value(OVERLAY, ob + prop::CRTC_W);
        let h = state.last_value(OVERLAY, ob + prop::CRTC_H);
        (w, h)
    };
    assert_eq!(fitted(&s), (Some(1024), Some(576)));
    // a hot-plug with the TV still asleep: nothing changes
    assert_eq!(
        d.hotplug().unwrap(),
        Hotplug::NoSink {
            connection: Connection::Connected
        }
    );
    assert_eq!(modesets(&s).1, 0);

    // the TV wakes: its EDID and modes; the screen goes to Auto's 1080p60 at once (not its
    // preferred 2160p60: Auto stops at 1080p60), the UI plane refitted in the same commit
    st(&s).sink = sink(Connection::Connected, tv_modes(), Some(edid(1)));
    assert_eq!(
        d.hotplug().unwrap(),
        Hotplug::NewSink {
            ui: tv_modes()[0].clone(),
            switched: true
        }
    );
    let (mode, n) = modesets(&s);
    assert_eq!(n, 1);
    assert_eq!(mode, Some(modeinfo_bytes(&tv_modes()[0]).to_vec()));
    assert_eq!(d.output().mode, tv_modes()[0]);
    assert_eq!(d.output().dynamic, Dynamic::Sdr);
    assert_eq!(d.mode_list(), (tv_modes(), 0));
    assert_eq!(d.sink_edid().map(|e| e.manufacturer.len()), Some(3));
    assert_eq!(fitted(&s), (Some(1920), Some(1080)));
    {
        let state = st(&s);
        let (c, _) = state.commits.last().unwrap();
        assert!(
            value(c, OVERLAY, ob + prop::FB_ID).unwrap() > 0,
            "the UI stays up"
        );
    }

    // standby again: hot plug up but no EDID, the kernel back to its fallback list; and then
    // unplugged. The mode, the modes and the EDID stay; nothing is committed.
    let commits = st(&s).commits.len();
    for gone in [
        sink(Connection::Connected, no_edid_modes(), None),
        sink(Connection::Disconnected, Vec::new(), None),
        sink(Connection::Connected, no_edid_modes(), Some(Vec::new())),
    ] {
        let connection = gone.connection;
        st(&s).sink = gone;
        assert_eq!(d.hotplug().unwrap(), Hotplug::NoSink { connection });
    }
    assert_eq!(st(&s).commits.len(), commits);
    assert_eq!(d.output().mode, tv_modes()[0]);
    assert_eq!(d.mode_list(), (tv_modes(), 0));
    assert!(d.sink_edid().is_some(), "the last TV's EDID kept");

    // awake again, the same TV: nothing to do
    st(&s).sink = sink(Connection::Connected, tv_modes(), Some(edid(1)));
    assert_eq!(d.hotplug().unwrap(), Hotplug::Unchanged);
    assert_eq!(st(&s).commits.len(), commits);
    assert_eq!(st(&s).probes, 6);
}

#[test]
fn a_file_playing_is_left_alone_unless_its_mode_is_gone() {
    let (dev, s) = FakeDevice::pi5(tv_modes(), 1, Some(edid(1)));
    let d = Display::with_device(Box::new(dev), config()).unwrap();
    let released = Arc::new(AtomicUsize::new(0));
    let film = OutputRequest {
        mode: tv_modes()[2].clone(),
        dynamic: Dynamic::Sdr,
        hdr: None,
        max_bpc: 8,
        colorspace: "Default".into(),
    };
    d.set_output(&film, Some(frame(1, &released, false)))
        .unwrap();
    d.set_driven(true);
    let (_, sets) = modesets(&s);
    // a receiver switched on in between: a new EDID, its preferred mode 1080p60, the film's
    // 2160p23.976 still there. The film stays; the UI mode changes for its end.
    let mut receiver = tv_modes();
    receiver[1].type_ = 0x40;
    receiver[0].type_ = 0x48;
    st(&s).sink = sink(Connection::Connected, receiver.clone(), Some(edid(2)));
    assert_eq!(
        d.hotplug().unwrap(),
        Hotplug::NewSink {
            ui: receiver[0].clone(),
            switched: false
        }
    );
    assert_eq!(modesets(&s).1, sets, "no modeset during the file");
    assert_eq!(d.output().mode, tv_modes()[2]);
    // the TV goes to standby during the film: nothing either
    st(&s).sink = sink(Connection::Connected, no_edid_modes(), None);
    assert!(matches!(d.hotplug().unwrap(), Hotplug::NoSink { .. }));
    assert_eq!(modesets(&s).1, sets);
    // the file ends: the new UI mode
    d.set_driven(false);
    d.restore_ui().unwrap();
    assert_eq!(modesets(&s).0, Some(modeinfo_bytes(&receiver[0]).to_vec()));
    assert_eq!(released.load(Ordering::SeqCst), 1);

    // the next film, then a sink without its mode: the file has to stop; nothing committed
    d.set_output(&film, Some(frame(2, &released, false)))
        .unwrap();
    let commits = st(&s).commits.len();
    let hd_only: Vec<ModeTiming> = vec![receiver[0].clone(), receiver[3].clone()];
    st(&s).sink = sink(Connection::Connected, hd_only.clone(), Some(edid(3)));
    assert_eq!(
        d.hotplug().unwrap(),
        Hotplug::PlayingModeGone {
            playing: tv_modes()[2].clone(),
            ui: receiver[0].clone()
        }
    );
    assert_eq!(st(&s).commits.len(), commits);
    assert_eq!(d.mode_list(), (hd_only.clone(), 0));
    // its teardown goes to the new sink's UI mode
    d.restore_ui().unwrap();
    assert_eq!(d.output().mode, hd_only[0]);
}

#[test]
fn a_probe_that_fails_or_a_switch_refused_changes_nothing() {
    let (dev, s) = FakeDevice::pi5(no_edid_modes(), 0, None);
    let d = Display::with_device(Box::new(dev), config()).unwrap();
    st(&s).sink = sink(Connection::Connected, tv_modes(), Some(edid(1)));
    st(&s).fail_probes = 1;
    assert!(matches!(
        d.hotplug(),
        Err(DisplayError::Io("probing the connector", _))
    ));
    assert_eq!(d.mode_list(), (no_edid_modes(), 0));
    // the kernel refuses the switch: the screen and the modes as they were
    st(&s).fail_commits = 1;
    assert!(matches!(d.hotplug(), Err(DisplayError::Rejected(..))));
    assert_eq!(d.mode_list(), (no_edid_modes(), 0));
    assert_eq!(d.output().mode, no_edid_modes()[0]);
    assert!(d.sink_edid().is_none());
    // the next hot-plug tries again
    assert!(matches!(
        d.hotplug().unwrap(),
        Hotplug::NewSink { switched: true, .. }
    ));
    assert_eq!(d.output().mode, tv_modes()[0]);
}

#[test]
fn the_hotplug_plan() {
    let conn = |connection, modes: Vec<ModeTiming>, edid: Option<Vec<u8>>| ConnectorInfo {
        id: CONNECTOR,
        name: "HDMI-A-1".into(),
        connection,
        modes,
        props: Props::default(),
        edid,
        possible_crtcs: 1,
        current_crtc: Some(CRTC),
    };
    let asleep = conn(Connection::Connected, no_edid_modes(), None);
    let tv = conn(Connection::Connected, tv_modes(), Some(edid(1)));
    let lowres = &no_edid_modes()[0];
    // asleep at start, the TV wakes: Auto's 1080p60
    assert_eq!(
        plan_hotplug(&asleep, &tv, lowres, false, None),
        HotplugPlan::Adopt {
            ui: 0,
            switch: true
        }
    );
    assert_eq!(
        plan_hotplug(&asleep, &tv, lowres, true, None),
        HotplugPlan::PlayingModeGone { ui: 0 }
    );
    // already in it
    assert_eq!(
        plan_hotplug(&asleep, &tv, &tv_modes()[0], false, None),
        HotplugPlan::Adopt {
            ui: 0,
            switch: false
        }
    );
    // in its preferred 2160p60: down to 1080p60
    assert_eq!(
        plan_hotplug(&asleep, &tv, &tv_modes()[1], false, None),
        HotplugPlan::Adopt {
            ui: 0,
            switch: true
        }
    );
    // chosen with Auto off: 2160p60 stays
    let uhd = ModeKey::of(&tv_modes()[1]);
    assert_eq!(
        plan_hotplug(&asleep, &tv, &tv_modes()[1], false, uhd),
        HotplugPlan::Adopt {
            ui: 1,
            switch: false
        }
    );
    // the same TV, the TV asleep, unplugged, unknown
    assert_eq!(
        plan_hotplug(&tv, &tv, lowres, false, None),
        HotplugPlan::Unchanged
    );
    assert_eq!(
        plan_hotplug(&tv, &asleep, &tv_modes()[1], false, None),
        HotplugPlan::NoSink
    );
    for c in [Connection::Disconnected, Connection::Unknown] {
        let found = conn(c, tv_modes(), Some(edid(1)));
        assert_eq!(
            plan_hotplug(&tv, &found, lowres, false, None),
            HotplugPlan::NoSink
        );
    }
    let no_modes = conn(Connection::Connected, Vec::new(), Some(edid(1)));
    assert_eq!(
        plan_hotplug(&tv, &no_modes, lowres, false, None),
        HotplugPlan::NoSink
    );
    // nothing within Auto's cap: the preferred mode, else the first
    let uhd_only = vec![tv_modes()[2].clone(), tv_modes()[1].clone()];
    let big = conn(Connection::Connected, uhd_only.clone(), Some(edid(2)));
    assert_eq!(
        plan_hotplug(&tv, &big, &tv_modes()[0], false, None),
        HotplugPlan::Adopt {
            ui: 1,
            switch: true
        }
    );
    let mut plain = uhd_only;
    plain[1].type_ = 0x40;
    let unsure = conn(Connection::Connected, plain, Some(edid(3)));
    assert_eq!(
        plan_hotplug(&tv, &unsure, &tv_modes()[2], false, None),
        HotplugPlan::Adopt {
            ui: 0,
            switch: false
        }
    );
}

#[test]
fn without_a_hotplug_the_tv_is_found_by_looking_for_its_edid() {
    // the standby boot; the TV will wake without pulsing hot plug
    let (dev, s) = FakeDevice::pi5(no_edid_modes(), 0, None);
    let d = Display::with_device(Box::new(dev), config()).unwrap();
    assert_eq!(d.edid_recheck(), Some(Duration::from_millis(5000)));
    // looks while it sleeps: the DDC bus only, no probe (no kernel log line), nothing done
    for _ in 0..3 {
        assert_eq!(d.recheck().unwrap(), None);
    }
    assert_eq!(looks(&s), (3, 0));
    assert_eq!(modesets(&s).1, 0);
    // the TV wakes: the next look probes once and switches to Auto's mode
    st(&s).sink = sink(Connection::Connected, tv_modes(), Some(edid(1)));
    assert_eq!(
        d.recheck().unwrap(),
        Some(Hotplug::NewSink {
            ui: tv_modes()[0].clone(),
            switched: true
        })
    );
    assert_eq!(looks(&s), (4, 1));
    assert_eq!(d.output().mode, tv_modes()[0]);
    // an EDID: no more looking
    assert_eq!(d.edid_recheck(), None);
    assert_eq!(d.recheck().unwrap(), None);
    assert_eq!(st(&s).ddc_checks, 4);

    // standby with a hot-plug: the mode stays, and the looking starts again
    st(&s).sink = sink(Connection::Connected, no_edid_modes(), None);
    assert!(matches!(d.hotplug().unwrap(), Hotplug::NoSink { .. }));
    assert_eq!(d.edid_recheck(), Some(Duration::from_millis(5000)));
    assert_eq!(d.output().mode, tv_modes()[0]);
    // the same TV back: its EDID and modes are the known ones; looking stops
    st(&s).sink = sink(Connection::Connected, tv_modes(), Some(edid(1)));
    assert_eq!(d.recheck().unwrap(), Some(Hotplug::Unchanged));
    assert_eq!(d.edid_recheck(), None);
}

#[test]
fn no_looking_during_playback_when_off_or_without_a_ddc_bus() {
    // during playback: none
    let (dev, s) = FakeDevice::pi5(no_edid_modes(), 0, None);
    let d = Display::with_device(Box::new(dev), config()).unwrap();
    let released = Arc::new(AtomicUsize::new(0));
    let film = OutputRequest {
        mode: no_edid_modes()[1].clone(),
        dynamic: Dynamic::Sdr,
        hdr: None,
        max_bpc: 8,
        colorspace: "Default".into(),
    };
    d.set_output(&film, Some(frame(1, &released, false)))
        .unwrap();
    assert_eq!(d.edid_recheck(), None);
    st(&s).sink = sink(Connection::Connected, tv_modes(), Some(edid(1)));
    assert_eq!(d.recheck().unwrap(), None);
    assert_eq!(looks(&s), (0, 0));
    d.restore_ui().unwrap();
    assert!(d.edid_recheck().is_some(), "after the file, again");

    // the setting at zero: never
    let (dev, _) = FakeDevice::pi5(no_edid_modes(), 0, None);
    let off = DisplayConfig {
        edid_recheck: Duration::ZERO,
        ..config()
    };
    let d = Display::with_device(Box::new(dev), off).unwrap();
    assert_eq!(d.edid_recheck(), None);

    // no DDC bus to ask: each look is a probe, and still says nothing until the TV is there
    let (dev, s) = FakeDevice::pi5(no_edid_modes(), 0, None);
    st(&s).no_ddc = true;
    let d = Display::with_device(Box::new(dev), config()).unwrap();
    assert_eq!(d.recheck().unwrap(), None);
    assert_eq!(d.recheck().unwrap(), None);
    assert_eq!(looks(&s), (0, 2));
    st(&s).sink = sink(Connection::Connected, tv_modes(), Some(edid(1)));
    assert!(matches!(
        d.recheck().unwrap(),
        Some(Hotplug::NewSink { switched: true, .. })
    ));
    // and a TV found at open: no looking
    let (dev, _) = FakeDevice::pi5(tv_modes(), 1, Some(edid(1)));
    let d = Display::with_device(Box::new(dev), config()).unwrap();
    assert_eq!(d.edid_recheck(), None);
}

#[test]
fn a_refused_switch_is_tried_again_at_the_next_look() {
    let (dev, s) = FakeDevice::pi5(no_edid_modes(), 0, None);
    let d = Display::with_device(Box::new(dev), config()).unwrap();
    st(&s).sink = sink(Connection::Connected, tv_modes(), Some(edid(1)));
    // the kernel refuses the first switch: everything as it was, the looking goes on
    st(&s).fail_commits = 1;
    assert!(matches!(d.recheck(), Err(DisplayError::Rejected(..))));
    assert_eq!(d.output().mode, no_edid_modes()[0]);
    assert_eq!(d.mode_list(), (no_edid_modes(), 0));
    assert_eq!(d.edid_recheck(), Some(Duration::from_millis(5000)));
    // the next look switches
    assert!(matches!(
        d.recheck().unwrap(),
        Some(Hotplug::NewSink { switched: true, .. })
    ));
    assert_eq!(d.output().mode, tv_modes()[0]);
    assert_eq!(d.edid_recheck(), None);
    // the same after a refused switch on a hot-plug
    let (dev, s) = FakeDevice::pi5(no_edid_modes(), 0, None);
    let d = Display::with_device(Box::new(dev), config()).unwrap();
    st(&s).sink = sink(Connection::Connected, tv_modes(), Some(edid(1)));
    st(&s).fail_commits = 1;
    assert!(d.hotplug().is_err());
    assert!(
        d.edid_recheck().is_some(),
        "looking after a refused hot-plug switch"
    );
    assert!(matches!(
        d.recheck().unwrap(),
        Some(Hotplug::NewSink { switched: true, .. })
    ));
}

#[test]
fn a_bus_that_answers_without_an_edid_is_probed_less_and_less() {
    // the DDC answers, the kernel's probe finds no EDID (hot plug down, or an EDID it
    // rejects): one probe, then the next after twice the interval, then four times…; a
    // quiet bus starts over
    let every = Duration::from_millis(30);
    let (dev, s) = FakeDevice::pi5(no_edid_modes(), 0, None);
    let cfg = DisplayConfig {
        edid_recheck: every,
        ..config()
    };
    let d = Display::with_device(Box::new(dev), cfg).unwrap();
    st(&s).ddc_override = Some(true);
    for _ in 0..3 {
        assert_eq!(d.recheck().unwrap(), None);
    }
    assert_eq!(looks(&s), (3, 1));
    std::thread::sleep(every * 2 + Duration::from_millis(10));
    assert_eq!(d.recheck().unwrap(), None);
    assert_eq!(d.recheck().unwrap(), None);
    assert_eq!(
        looks(&s),
        (5, 2),
        "the second probe after 2x, then waiting 4x"
    );
    st(&s).ddc_override = Some(false);
    assert_eq!(d.recheck().unwrap(), None);
    st(&s).ddc_override = Some(true);
    assert_eq!(d.recheck().unwrap(), None);
    assert_eq!(looks(&s), (7, 3), "a quiet bus starts over");
    // the TV, once readable, is found by the next probe the wait allows
    st(&s).ddc_override = None;
    st(&s).sink = sink(Connection::Connected, tv_modes(), Some(edid(1)));
    assert_eq!(d.recheck().unwrap(), None, "still waiting");
    std::thread::sleep(every * 2 + Duration::from_millis(10));
    assert!(matches!(
        d.recheck().unwrap(),
        Some(Hotplug::NewSink { switched: true, .. })
    ));
}

// --- the settings' UI mode ---

fn key_of(m: &ModeTiming) -> ModeKey {
    ModeKey::of(m).unwrap()
}

/// A TV with an EDID, its preferred 2160p60 running.
fn open_tv(ui_mode: Option<ModeKey>) -> (Display, Arc<Mutex<FakeState>>) {
    let (dev, s) = FakeDevice::pi5(tv_modes(), 1, Some(edid(1)));
    let cfg = DisplayConfig {
        ui_mode,
        ..config()
    };
    (Display::with_device(Box::new(dev), cfg).unwrap(), s)
}

/// The last value a commit the kernel took set (failed and test commits left out).
fn made(s: &Arc<Mutex<FakeState>>, obj: u32, p: u32) -> Option<u64> {
    let state = st(s);
    state
        .commits
        .iter()
        .rev()
        .filter(|(_, f)| *f & (ATOMIC_TEST_ONLY | 0x8000_0000) == 0)
        .find_map(|(c, _)| value(c, obj, p))
}

/// Commits the kernel took.
fn taken(s: &Arc<Mutex<FakeState>>) -> usize {
    st(s)
        .commits
        .iter()
        .filter(|(_, f)| *f & (ATOMIC_TEST_ONLY | 0x8000_0000) == 0)
        .count()
}

#[test]
fn a_chosen_ui_mode_applies_at_once_and_one_not_offered_gives_auto_s_mode() {
    let (d, s) = open_tv(None);
    assert_eq!(d.ui_mode_outcome(), None, "resolved at the take-over");
    assert_eq!(d.output().mode, tv_modes()[1]);
    // Auto: 1080p60, not the TV's preferred 2160p60 the screen was left in
    d.take_over().unwrap();
    assert_eq!(d.ui_mode_outcome(), Some(UiModeOutcome::Auto));
    assert_eq!(d.output().mode, tv_modes()[0]);
    assert_eq!(d.ui_mode_index(), 0);
    let sets = modesets(&s).1;
    // 2160p60 chosen (Auto off: anything the TV offers): one SDR modeset to it
    let p4k = key_of(&tv_modes()[1]);
    assert_eq!(d.set_ui_mode(Some(p4k)), Some(UiModeOutcome::Applied(p4k)));
    assert_eq!(d.output().mode, tv_modes()[1]);
    assert_eq!(d.ui_mode_index(), 1);
    assert_eq!(modesets(&s).1, sets + 1);
    assert_eq!(made(&s, CONNECTOR, prop::HDR_OUTPUT_METADATA), Some(0));
    // the same choice again: nothing
    d.set_ui_mode(Some(p4k));
    assert_eq!(modesets(&s).1, sets + 1);
    // 720p50, which this TV doesn't list: Auto's mode
    let p720 = ModeKey {
        width: 1280,
        height: 720,
        millihertz: 50000,
    };
    assert_eq!(
        d.set_ui_mode(Some(p720)),
        Some(UiModeOutcome::NotOffered {
            wanted: p720,
            used: Some(key_of(&tv_modes()[0])),
        })
    );
    assert_eq!(d.output().mode, tv_modes()[0]);
    assert_eq!(modesets(&s).1, sets + 2);
    // Auto again: its mode, already on screen
    assert_eq!(d.set_ui_mode(None), Some(UiModeOutcome::Auto));
    assert_eq!(modesets(&s).1, sets + 2);
}

#[test]
fn a_refused_ui_mode_keeps_the_screen_and_is_not_tried_again() {
    let (d, s) = open_tv(None);
    st(&s).refuse_modes.push((1920, 1080, 148500));
    let p1080 = key_of(&tv_modes()[0]);
    let p4k = key_of(&tv_modes()[1]);
    let refused = UiModeOutcome::Refused {
        wanted: p1080,
        kept: Some(p4k),
    };
    assert_eq!(d.set_ui_mode(Some(p1080)), Some(refused));
    assert_eq!(d.output().mode, tv_modes()[1]);
    assert_eq!(d.ui_mode_index(), 1);
    let tried = st(&s).commits.len();
    // asked again (the screen thread at each pass, a file's end): no new attempt
    assert_eq!(d.set_ui_mode(Some(p1080)), Some(refused));
    d.restore_ui().unwrap();
    assert_eq!(st(&s).commits.len(), tried + 1, "the video plane off only");
    assert_eq!(d.ui_mode_outcome(), Some(refused));
    // another choice is tried
    let p23 = key_of(&tv_modes()[3]);
    assert_eq!(d.set_ui_mode(Some(p23)), Some(UiModeOutcome::Applied(p23)));
    assert_eq!(d.output().mode, tv_modes()[3]);
}

#[test]
fn the_chosen_ui_mode_at_start_else_auto_s_mode() {
    let p1080 = key_of(&tv_modes()[0]);
    // chosen and listed: the take-over switches to it
    let (d, _s) = open_tv(Some(p1080));
    assert_eq!(d.ui_mode_outcome(), None, "resolved at the take-over");
    d.take_over().unwrap();
    assert_eq!(d.output().mode, tv_modes()[0]);
    assert_eq!(d.ui_mode_outcome(), Some(UiModeOutcome::Applied(p1080)));
    // refused: the mode running stays
    let (d, s) = open_tv(Some(p1080));
    st(&s).refuse_modes.push((1920, 1080, 148500));
    d.take_over().unwrap();
    assert_eq!(d.output().mode, tv_modes()[1]);
    assert_eq!(
        d.ui_mode_outcome(),
        Some(UiModeOutcome::Refused {
            wanted: p1080,
            kept: Some(key_of(&tv_modes()[1])),
        })
    );
    // not listed, 1080p23.976 running: Auto's mode, 1080p60
    let (dev, _s) = FakeDevice::pi5(tv_modes(), 3, Some(edid(1)));
    let p50 = ModeKey {
        millihertz: 50000,
        ..p1080
    };
    let cfg = DisplayConfig {
        ui_mode: Some(p50),
        ..config()
    };
    let d = Display::with_device(Box::new(dev), cfg).unwrap();
    d.take_over().unwrap();
    assert_eq!(d.output().mode, tv_modes()[0]);
    assert!(matches!(
        d.ui_mode_outcome(),
        Some(UiModeOutcome::NotOffered { .. })
    ));
    // Auto: 1080p60 whatever the screen was left in, 1080p23.976 or the preferred 2160p60
    for running in [3, 1, 0] {
        let (dev, _s) = FakeDevice::pi5(tv_modes(), running, Some(edid(1)));
        let d = Display::with_device(Box::new(dev), config()).unwrap();
        d.take_over().unwrap();
        assert_eq!(d.output().mode, tv_modes()[0], "from {running}");
        assert_eq!(d.ui_mode_outcome(), Some(UiModeOutcome::Auto));
    }
    // Auto's mode refused at the take-over: the mode running stays
    let (d, s) = open_tv(None);
    st(&s).refuse_modes.push((1920, 1080, 148500));
    d.take_over().unwrap();
    assert_eq!(d.output().mode, tv_modes()[1]);
    assert_eq!(d.ui_mode_outcome(), Some(UiModeOutcome::Auto));
}

#[test]
fn the_chosen_ui_mode_waits_for_a_tv_and_follows_each_connection() {
    // the TV in standby at start: the choice waits for its modes
    let (dev, s) = FakeDevice::pi5(no_edid_modes(), 0, None);
    let d = Display::with_device(Box::new(dev), config()).unwrap();
    let p1080 = key_of(&tv_modes()[0]);
    assert_eq!(d.set_ui_mode(Some(p1080)), None);
    assert_eq!(d.output().mode, no_edid_modes()[0]);
    // the TV wakes: its 1080p60, not its preferred 2160p60
    st(&s).sink = sink(Connection::Connected, tv_modes(), Some(edid(1)));
    assert_eq!(
        d.hotplug().unwrap(),
        Hotplug::NewSink {
            ui: tv_modes()[0].clone(),
            switched: true
        }
    );
    assert_eq!(d.output().mode, tv_modes()[0]);
    assert_eq!(d.ui_mode_outcome(), Some(UiModeOutcome::Applied(p1080)));
    // a sink without 1080p60 nor anything else within Auto's cap: its preferred mode
    let uhd_only = vec![tv_modes()[2].clone(), tv_modes()[1].clone()];
    st(&s).sink = sink(Connection::Connected, uhd_only.clone(), Some(edid(2)));
    assert_eq!(
        d.hotplug().unwrap(),
        Hotplug::NewSink {
            ui: uhd_only[1].clone(),
            switched: true
        }
    );
    assert_eq!(
        d.ui_mode_outcome(),
        Some(UiModeOutcome::NotOffered {
            wanted: p1080,
            used: Some(key_of(&uhd_only[1])),
        })
    );
    // the first TV back: the choice again
    st(&s).sink = sink(Connection::Connected, tv_modes(), Some(edid(1)));
    assert!(matches!(
        d.hotplug().unwrap(),
        Hotplug::NewSink { switched: true, .. }
    ));
    assert_eq!(d.output().mode, tv_modes()[0]);
    // Auto: 1080p60, already on screen
    assert_eq!(d.set_ui_mode(None), Some(UiModeOutcome::Auto));
    assert_eq!(d.output().mode, tv_modes()[0]);
    // a TV that lists 2160p60 but whose switch to it is refused: the screen stays
    let p4k = key_of(&tv_modes()[1]);
    st(&s).refuse_modes.push((3840, 2160, 594000));
    d.set_ui_mode(Some(p4k));
    assert_eq!(d.output().mode, tv_modes()[0]);
    assert!(matches!(
        d.ui_mode_outcome(),
        Some(UiModeOutcome::Refused { .. })
    ));
    // a new sink whose switch to the chosen 2160p60 is refused: Auto's mode at once
    st(&s).sink = sink(Connection::Connected, tv_modes(), Some(edid(4)));
    st(&s).commits.clear();
    assert!(matches!(
        d.hotplug().unwrap(),
        Hotplug::NewSink { switched: true, .. }
    ));
    assert_eq!(d.output().mode, tv_modes()[0]);
    assert_eq!(
        d.ui_mode_outcome(),
        Some(UiModeOutcome::Refused {
            wanted: p4k,
            kept: Some(p1080),
        })
    );
}

#[test]
fn a_ui_mode_chosen_during_playback_comes_at_the_file_s_end() {
    let (d, s) = open_tv(None);
    let released = Arc::new(AtomicUsize::new(0));
    // an HDR film in 2160p23.976
    d.set_output(
        &hdr10_request_on(&tv_modes()[2]),
        Some(frame(11, &released, true)),
    )
    .unwrap();
    d.set_driven(true);
    let p4k = key_of(&tv_modes()[1]);
    let sets = modesets(&s).1;
    assert_eq!(d.set_ui_mode(Some(p4k)), Some(UiModeOutcome::Applied(p4k)));
    assert_eq!(modesets(&s).1, sets, "nothing during the file");
    assert_eq!(d.output().dynamic, Dynamic::Hdr10);
    d.set_driven(false);
    d.restore_ui().unwrap();
    assert_eq!(d.output().mode, tv_modes()[1]);
    assert_eq!(d.output().dynamic, Dynamic::Sdr);
    assert_eq!(made(&s, CONNECTOR, prop::HDR_OUTPUT_METADATA), Some(0));
    // the next film starts from the chosen mode: the player's list has it as the UI mode
    assert_eq!(d.mode_list().1, 1);
    // a file's end whose UI mode the kernel refuses: Auto's mode
    d.set_output(
        &hdr10_request_on(&tv_modes()[2]),
        Some(frame(12, &released, true)),
    )
    .unwrap();
    st(&s).refuse_modes.push((3840, 2160, 594000));
    d.restore_ui().unwrap();
    assert_eq!(d.output().mode, tv_modes()[0]);
    assert_eq!(d.output().dynamic, Dynamic::Sdr);
    assert_eq!(
        d.ui_mode_outcome(),
        Some(UiModeOutcome::Refused {
            wanted: p4k,
            kept: Some(key_of(&tv_modes()[0])),
        })
    );
    drop(d);
    assert_eq!(released.load(Ordering::SeqCst), 2);
}

/// Auto's cap is the UI mode's only: from Auto's 1080p60, a file's own mode (2160p23.976 in
/// HDR10) is set as the player asks, and its end goes back to 1080p60 in SDR.
#[test]
fn a_file_s_mode_is_not_held_to_auto_s_cap() {
    let (d, s) = open_tv(None);
    d.take_over().unwrap();
    assert_eq!(d.output().mode, tv_modes()[0]);
    let released = Arc::new(AtomicUsize::new(0));
    d.set_output(
        &hdr10_request_on(&tv_modes()[2]),
        Some(frame(21, &released, true)),
    )
    .unwrap();
    assert_eq!(d.output().mode, tv_modes()[2]);
    assert_eq!(d.output().dynamic, Dynamic::Hdr10);
    assert!(made(&s, CONNECTOR, prop::HDR_OUTPUT_METADATA).is_some_and(|b| b != 0));
    // the player's list: the TV's modes, 1080p60 as the UI mode to choose from
    assert_eq!(d.mode_list(), (tv_modes(), 0));
    d.restore_ui().unwrap();
    assert_eq!(d.output().mode, tv_modes()[0]);
    assert_eq!(d.output().dynamic, Dynamic::Sdr);
    assert_eq!(d.ui_mode_outcome(), Some(UiModeOutcome::Auto));
    drop(d);
    assert_eq!(released.load(Ordering::SeqCst), 1);
}

fn hdr10_request_on(mode: &ModeTiming) -> OutputRequest {
    OutputRequest {
        mode: mode.clone(),
        ..hdr10_request()
    }
}

#[test]
fn the_ui_plane_fits_each_ui_mode() {
    // the UI drawn at 1080p, scaled to each mode with its aspect kept
    let listed = vec![
        cea(1920, 1080, 148500, 2200, 1125),
        cea(1280, 720, 74250, 1650, 750),
        cea(3840, 2160, 594000, 4400, 2250),
        cea(4096, 2160, 594000, 4400, 2250),
        ModeTiming {
            type_: 0x40,
            ..cea(1024, 768, 65000, 1344, 806)
        },
    ];
    let (dev, s) = FakeDevice::pi5(listed.clone(), 0, Some(edid(1)));
    let cfg = DisplayConfig {
        ui_size: (1920, 1080),
        ..config()
    };
    let d = Display::with_device(Box::new(dev), cfg).unwrap();
    let ob = prop::OVERLAY_BASE;
    for (m, rect) in listed.iter().zip([
        (0, 0, 1920, 1080),
        (0, 0, 1280, 720),
        (0, 0, 3840, 2160),
        (128, 0, 3840, 2160),
        (0, 96, 1024, 576),
    ]) {
        d.set_ui_mode(Some(key_of(m)));
        assert_eq!(d.output().mode, *m);
        let ui = d.ui_surface().unwrap();
        assert_eq!((ui.width(), ui.height()), (1920, 1080));
        d.submit_ui(ui).unwrap();
        let got = (
            made(&s, OVERLAY, ob + prop::CRTC_X),
            made(&s, OVERLAY, ob + prop::CRTC_Y),
            made(&s, OVERLAY, ob + prop::CRTC_W),
            made(&s, OVERLAY, ob + prop::CRTC_H),
        );
        let (x, y, w, h) = rect;
        assert_eq!(got, (Some(x), Some(y), Some(w), Some(h)), "{}", m.name);
        assert_eq!(made(&s, OVERLAY, ob + prop::SRC_W), Some(1920 << 16));
        assert_eq!(made(&s, OVERLAY, ob + prop::SRC_H), Some(1080 << 16));
    }
    assert!(taken(&s) > 0);
}

fn sub_image(canvas: Canvas, rect: Rect) -> SubImage {
    SubImage {
        canvas,
        rect,
        pixels: vec![0xffff_ffff; (rect.w * rect.h) as usize],
    }
}

fn sdr_1080p24() -> OutputRequest {
    OutputRequest {
        mode: cea(1920, 1080, 74176, 2750, 1125),
        dynamic: Dynamic::Sdr,
        hdr: None,
        max_bpc: 8,
        colorspace: "Default".into(),
    }
}

#[test]
fn subtitles_ride_on_the_frames_commit_between_video_and_ui() {
    let (d, s) = open();
    assert!(d.has_subtitle_plane());
    let released = Arc::new(AtomicUsize::new(0));
    // a 1080p PGS line over 1080p video on the 2160p mode: scaled by two
    let req = OutputRequest {
        mode: modes()[1].clone(),
        ..sdr_1080p24()
    };
    d.set_output(&req, Some(frame_sized(1, &released, false, 1920, 1080)))
        .unwrap();
    d.set_driven(true);
    d.wait_event(Duration::from_millis(100)).unwrap();
    let line = Rect {
        x: 400,
        y: 900,
        w: 1120,
        h: 100,
    };
    let a = d
        .subtitle_buffer(&sub_image(Canvas::Track { w: 1920, h: 1080 }, line))
        .unwrap()
        .unwrap();
    assert_eq!((a.width(), a.height()), (1120, 100));
    let weak = Arc::downgrade(&a);
    let commits = st(&s).commits.len();
    d.show_subtitle(Some(a)).unwrap();
    assert_eq!(st(&s).commits.len(), commits, "driven: waits for the frame");
    assert!(
        d.present(frame_sized(2, &released, false, 1920, 1080))
            .unwrap()
            .is_none()
    );
    {
        let state = st(&s);
        let (c, flags) = state.commits.last().unwrap();
        assert_eq!(*flags, ATOMIC_NONBLOCK | PAGE_FLIP_EVENT);
        let o = prop::OVERLAY2_BASE;
        assert!(value(c, PRIMARY, prop::PRIMARY_BASE + prop::FB_ID).unwrap() > 0);
        assert!(value(c, OVERLAY2, o + prop::FB_ID).unwrap() > 0);
        assert_eq!(value(c, OVERLAY2, o + prop::SRC_W), Some(1120 << 16));
        assert_eq!(value(c, OVERLAY2, o + prop::SRC_H), Some(100 << 16));
        assert_eq!(value(c, OVERLAY2, o + prop::CRTC_X), Some(800));
        assert_eq!(value(c, OVERLAY2, o + prop::CRTC_Y), Some(1800));
        assert_eq!(value(c, OVERLAY2, o + prop::CRTC_W), Some(2240));
        assert_eq!(value(c, OVERLAY2, o + prop::CRTC_H), Some(200));
        assert_eq!(value(c, OVERLAY2, o + prop::ZPOS), Some(1));
        assert_eq!(value(c, OVERLAY2, o + prop::BLEND), Some(1));
        assert_eq!(value(c, OVERLAY2, o + prop::ALPHA), Some(0xffff));
    }
    d.wait_event(Duration::from_millis(100)).unwrap().unwrap();
    assert!(weak.upgrade().is_some(), "on screen: held");
    // the next cue replaces it; the old buffer goes only after that flip
    let b = d
        .subtitle_buffer(&sub_image(Canvas::Track { w: 1920, h: 1080 }, line))
        .unwrap();
    d.show_subtitle(b).unwrap();
    d.idle_refresh().unwrap();
    assert!(weak.upgrade().is_some(), "replaced, not flipped yet");
    d.wait_event(Duration::from_millis(100)).unwrap().unwrap();
    assert!(weak.upgrade().is_none(), "gone after the flip");
    // hidden with the next commit: FB_ID 0, CRTC_ID 0
    d.show_subtitle(None).unwrap();
    d.idle_refresh().unwrap();
    {
        let state = st(&s);
        let (c, _) = state.commits.last().unwrap();
        let o = prop::OVERLAY2_BASE;
        assert_eq!(value(c, OVERLAY2, o + prop::FB_ID), Some(0));
        assert_eq!(value(c, OVERLAY2, o + prop::CRTC_ID), Some(0));
    }
    d.wait_event(Duration::from_millis(100)).unwrap().unwrap();
    assert!(d.subtitle_shown().is_none());
}

#[test]
fn subtitles_follow_a_modeset_and_go_with_the_video() {
    let (d, s) = open();
    let released = Arc::new(AtomicUsize::new(0));
    // a cropped 1920x800 encode with a 1920x1080 canvas, on a 1080p mode
    d.set_output(
        &sdr_1080p24(),
        Some(frame_sized(1, &released, false, 1920, 800)),
    )
    .unwrap();
    let line = Rect {
        x: 400,
        y: 960,
        w: 1120,
        h: 80,
    };
    let sub = d
        .subtitle_buffer(&sub_image(Canvas::Track { w: 1920, h: 1080 }, line))
        .unwrap();
    // not driven: a commit of its own, blocking
    d.show_subtitle(sub).unwrap();
    {
        let state = st(&s);
        let (c, flags) = state.commits.last().unwrap();
        assert_eq!(*flags, 0);
        let o = prop::OVERLAY2_BASE;
        // the canvas fills the 16:9 screen: the line stays below the picture
        assert_eq!(value(c, OVERLAY2, o + prop::CRTC_Y), Some(960));
        assert_eq!(value(c, OVERLAY2, o + prop::CRTC_H), Some(80));
    }
    // a modeset to 2160p places it again in the same commit
    let req = OutputRequest {
        mode: modes()[1].clone(),
        ..sdr_1080p24()
    };
    d.set_output(&req, Some(frame_sized(2, &released, false, 1920, 800)))
        .unwrap();
    {
        let state = st(&s);
        let (c, _) = state.commits.last().unwrap();
        let o = prop::OVERLAY2_BASE;
        assert!(value(c, CRTC, prop::MODE_ID).is_some());
        assert_eq!(value(c, OVERLAY2, o + prop::CRTC_Y), Some(1920));
        assert_eq!(value(c, OVERLAY2, o + prop::CRTC_W), Some(2240));
    }
    assert!(d.subtitle_shown().is_some());
    // the file ends: back to the UI mode with the subtitle plane off
    d.restore_ui().unwrap();
    assert!(d.subtitle_shown().is_none());
    let state = st(&s);
    let (c, _) = state.commits.last().unwrap();
    assert_eq!(
        value(c, OVERLAY2, prop::OVERLAY2_BASE + prop::FB_ID),
        Some(0)
    );
}

#[test]
fn without_a_third_plane_subtitles_are_off_and_the_fake_checks_planes() {
    let (mut dev, s) = FakeDevice::pi5(modes(), 0, None);
    dev.remove_plane(OVERLAY2);
    let d = Display::with_device(Box::new(dev), config()).unwrap();
    assert!(!d.has_subtitle_plane());
    let img = sub_image(
        Canvas::Screen,
        Rect {
            x: 0,
            y: 0,
            w: 4,
            h: 2,
        },
    );
    assert!(d.subtitle_buffer(&img).unwrap().is_none());
    d.show_subtitle(None).unwrap();
    // the UI keeps zpos 1 with no subtitle plane under it
    d.submit_ui(d.ui_surface().unwrap()).unwrap();
    let ob = prop::OVERLAY_BASE;
    assert_eq!(st(&s).last_value(OVERLAY, ob + prop::ZPOS), Some(1));
    // the kernel's limits, as the fake models them
    let (mut dev, _s) = FakeDevice::pi5(modes(), 0, None);
    let buf = dev.create_dumb(4, 2).unwrap();
    let o = prop::OVERLAY2_BASE;
    let plane = |src_w: u64, crtc_w: u64, z: u64| {
        vec![
            (OVERLAY2, o + prop::FB_ID, u64::from(buf.fb_id())),
            (OVERLAY2, o + prop::SRC_W, src_w << 16),
            (OVERLAY2, o + prop::SRC_H, 2 << 16),
            (OVERLAY2, o + prop::CRTC_W, crtc_w),
            (OVERLAY2, o + prop::CRTC_H, 2),
            (OVERLAY2, o + prop::ZPOS, z),
        ]
    };
    assert!(dev.commit(&plane(4, 400, 1), 0, 0).is_ok(), "any upscale");
    let err = |r: std::io::Result<()>| r.unwrap_err().raw_os_error();
    assert_eq!(err(dev.commit(&plane(5, 4, 1), 0, 0)), Some(libc::ENOSPC));
    assert_eq!(err(dev.commit(&plane(4, 0, 1), 0, 0)), Some(libc::EINVAL));
    assert_eq!(err(dev.commit(&plane(4, 4, 18), 0, 0)), Some(libc::EINVAL));
}

#[test]
fn a_refused_subtitle_picture_never_costs_a_frame() {
    let (d, s) = open();
    let released = Arc::new(AtomicUsize::new(0));
    d.set_output(
        &sdr_1080p24(),
        Some(frame_sized(1, &released, false, 1920, 1080)),
    )
    .unwrap();
    d.set_driven(true);
    d.wait_event(Duration::from_millis(100)).unwrap();
    let line = Rect {
        x: 400,
        y: 900,
        w: 1120,
        h: 100,
    };
    let canvas = Canvas::Track { w: 1920, h: 1080 };
    // the kernel takes no picture on the subtitle plane (a scaler memory it lacks)
    st(&s).refuse_plane = Some((OVERLAY2, libc::ENOMEM));
    let o = prop::OVERLAY2_BASE;
    for n in 2..5 {
        let sub = d.subtitle_buffer(&sub_image(canvas, line)).unwrap();
        d.show_subtitle(sub).unwrap();
        assert!(
            d.present(frame_sized(n, &released, false, 1920, 1080))
                .unwrap()
                .is_none(),
            "the frame went up"
        );
        {
            let state = st(&s);
            let (c, flags) = state.commits.last().unwrap();
            assert_eq!(*flags, ATOMIC_NONBLOCK | PAGE_FLIP_EVENT, "not refused");
            assert!(value(c, PRIMARY, prop::PRIMARY_BASE + prop::FB_ID).unwrap() > 0);
            assert_eq!(value(c, OVERLAY2, o + prop::FB_ID), Some(0));
        }
        assert!(d.subtitle_shown().is_none());
        d.wait_event(Duration::from_millis(100)).unwrap().unwrap();
    }
    // paused (not driven): the commit of its own falls back the same way
    d.set_driven(false);
    let sub = d.subtitle_buffer(&sub_image(canvas, line)).unwrap();
    d.show_subtitle(sub).unwrap();
    assert!(d.subtitle_shown().is_none());
    // taken again: shown
    st(&s).refuse_plane = None;
    d.set_driven(true);
    let sub = d.subtitle_buffer(&sub_image(canvas, line)).unwrap();
    d.show_subtitle(sub).unwrap();
    assert!(
        d.present(frame_sized(9, &released, false, 1920, 1080))
            .unwrap()
            .is_none()
    );
    {
        let state = st(&s);
        let (c, _) = state.commits.last().unwrap();
        assert!(value(c, OVERLAY2, o + prop::FB_ID).unwrap() > 0);
    }
    d.wait_event(Duration::from_millis(100)).unwrap().unwrap();
    assert!(d.subtitle_shown().is_some());
    // a modeset the picture would fail goes through without it
    st(&s).refuse_plane = Some((OVERLAY2, libc::ENOMEM));
    let req = OutputRequest {
        mode: modes()[1].clone(),
        ..sdr_1080p24()
    };
    d.set_output(&req, Some(frame_sized(10, &released, false, 1920, 1080)))
        .unwrap();
    assert!(d.subtitle_shown().is_none());
    let state = st(&s);
    let (c, _) = state.commits.last().unwrap();
    assert!(value(c, CRTC, prop::MODE_ID).is_some());
    assert_eq!(value(c, OVERLAY2, o + prop::FB_ID), Some(0));
}

#[test]
fn the_fake_refuses_what_vc4_cannot_shrink() {
    let (mut dev, state) = FakeDevice::pi5(modes(), 0, None);
    let fb = 9_999u32;
    state.lock().unwrap().dumb_sizes.insert(fb, (1024, 64));
    let o = prop::OVERLAY2_BASE;
    let plane = |src_w: u64, crtc_w: u64| {
        vec![
            (OVERLAY2, o + prop::FB_ID, u64::from(fb)),
            (OVERLAY2, o + prop::SRC_W, src_w << 16),
            (OVERLAY2, o + prop::SRC_H, 64 << 16),
            (OVERLAY2, o + prop::CRTC_W, crtc_w),
            (OVERLAY2, o + prop::CRTC_H, 64),
        ]
    };
    // 1024 onto 33: 31 times smaller, taken; onto 32: 32 times, refused (EINVAL)
    assert!(dev.commit(&plane(1024, 33), ATOMIC_TEST_ONLY, 0).is_ok());
    let refused = dev
        .commit(&plane(1024, 32), ATOMIC_TEST_ONLY, 0)
        .unwrap_err();
    assert_eq!(refused.raw_os_error(), Some(libc::EINVAL));
    // up by any factor
    assert!(dev.commit(&plane(16, 1920), ATOMIC_TEST_ONLY, 0).is_ok());
}

mod gpu;
mod hold;
mod tap;
