// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! One file after another: the output kept between them (an open while a file plays; the end
//! of a file said to be followed), how many mode changes that takes, what ends it, and that
//! nothing of the last file is held when the next one's decoder opens.

use tern_core::hdr::ContentLight;
use tern_core::status::{FailureKind, Fallback};
use tern_display::Hotplug;
use tern_display::fake::{CONNECTOR, CRTC, FakeSink, PRIMARY, TEST_ONLY, prop};

use super::*;
use crate::fake::FakeOther;
use crate::player::HOLD;

/// Long enough never to end by itself in a test.
const LONG: u32 = 24 * 3600;
/// Short enough to play out at once.
const SHORT: u32 = 24;

/// The modes set in these tests, as [`Follow::modesets`] lists them.
const UI: (u16, u16, u32) = (1920, 1080, 148500);
const FILM: (u16, u16, u32) = (1920, 1080, 74176);
const FILM_24: (u16, u16, u32) = (1920, 1080, 74250);

/// A next file at 24 fps, not 23.976.
fn at_24() -> FakeOther {
    FakeOther {
        rate: FrameRate::new(24, 1),
        dynamic: Dynamic::Sdr,
        light: None,
        size: (1920, 1080),
    }
}

/// What is held of the files before, as a decoder opens: frames alive, framebuffers alive,
/// the video plane's framebuffer.
type HeldAtOpen = (usize, usize, Option<u64>);

/// A player whose decoders, as each opens, note what is still held.
struct Follow {
    t: Test,
    held: Arc<Mutex<Vec<HeldAtOpen>>>,
}

impl Follow {
    fn new(frames: u32, edit: impl FnOnce(&mut FakeBackend)) -> Follow {
        Follow::with(frames, settings(), modes(), edit)
    }

    fn with(
        frames: u32,
        s: Settings,
        modes: Vec<ModeTiming>,
        edit: impl FnOnce(&mut FakeBackend),
    ) -> Follow {
        let (dev, fake) = FakeDevice::pi5(modes, 0, None);
        let display = Arc::new(
            Display::with_device(Box::new(dev), DisplayConfig::from_settings(&s))
                .expect("the fake display opens"),
        );
        let held = Arc::new(Mutex::new(Vec::new()));
        let mut backend = FakeBackend::new(frames, FrameRate::new(24000, 1001));
        let (alive, state, log) = (backend.frames_alive.clone(), fake.clone(), held.clone());
        backend.at_decoder = Some(Arc::new(move || {
            let st = state.lock().unwrap();
            log.lock().unwrap().push((
                alive.load(Ordering::SeqCst),
                st.fbs.len() - st.removed_fbs.len(),
                st.last_value(PRIMARY, prop::PRIMARY_BASE + prop::FB_ID),
            ));
        }));
        edit(&mut backend);
        let backend = Arc::new(backend);
        let (tx, rx) = mpsc::channel();
        let p = Player::new(backend.clone(), display.clone(), s, tx).expect("the player starts");
        Follow {
            t: Test {
                p,
                display,
                fake,
                backend,
                rx,
            },
            held,
        }
    }

    /// Opens `name` and waits until it plays: the events until then.
    fn open(&mut self, name: &str) -> Vec<PlayerEvent> {
        self.t.p.open(Path::new(name));
        let ev = events_until(&self.t.rx, &PlayerEvent::Started, Duration::from_secs(10));
        assert_eq!(ev.last(), Some(&PlayerEvent::Started), "{name}: {ev:?}");
        ev
    }

    /// Plays `name` to its end, said to be followed: its output is held.
    fn followed(&mut self, name: &str) {
        self.t.p.open(Path::new(name));
        self.t.p.set_followed(true);
        self.t.ended(Duration::from_secs(20));
        assert!(self.t.display.output_held());
    }

    /// The modesets made, in order: width, height, pixel clock.
    fn modesets(&self) -> Vec<(u16, u16, u32)> {
        modesets(&self.t.fake)
    }

    /// Every decoder after the first found nothing of the file before it.
    fn nothing_was_held(&self) {
        let held = self.held.lock().unwrap();
        assert!(held.len() > 1, "{held:?}");
        assert!(held[1..].iter().all(|h| *h == (0, 0, Some(0))), "{held:?}");
    }

    fn no_display_set(&self) {
        let st = self.t.p.status();
        assert_eq!((st.display, st.output), (None, None));
    }
}

fn modesets(fake: &Mutex<FakeState>) -> Vec<(u16, u16, u32)> {
    let st = fake.lock().unwrap();
    st.commits
        .iter()
        .filter(|(_, flags)| flags & (TEST_ONLY | 0x8000_0000) == 0)
        .filter_map(|(c, _)| {
            let set = c.iter().find(|t| (t.0, t.1) == (CRTC, prop::MODE_ID))?;
            let m = st.blobs.get(&(set.2 as u32))?;
            Some((
                u16::from_ne_bytes([m[4], m[5]]),
                u16::from_ne_bytes([m[14], m[15]]),
                u32::from_ne_bytes([m[0], m[1], m[2], m[3]]),
            ))
        })
        .collect()
}

/// OK on the Up next card: the next file opens over the one playing, in the same output.
#[test]
fn an_open_over_a_file_keeps_the_same_output() {
    let mut f = Follow::new(LONG, |_| {});
    let ev = f.open("one.mkv");
    assert!(ev.contains(&PlayerEvent::ModeChanged), "{ev:?}");
    let first = f.t.p.status();
    assert!(first.display.is_some() && first.output.is_some());
    for n in 2..4 {
        let ev = f.open("next.mkv");
        assert_eq!(ev, [PlayerEvent::Opening, PlayerEvent::Started]);
        assert_eq!(f.modesets(), [FILM], "file {n}");
        assert_eq!(f.t.display.output().mode, modes()[3]);
        assert!(!f.t.display.output_held(), "taken");
        let st = f.t.p.status();
        assert_eq!(st.opened, n);
        assert_eq!((&st.display, &st.output), (&first.display, &first.output));
    }
    f.nothing_was_held();
    f.t.p.stop();
    let ev = events_until(&f.t.rx, &PlayerEvent::Stopped, Duration::from_secs(5));
    assert_eq!(ev, [PlayerEvent::Stopped]);
    assert_eq!(f.modesets(), [FILM, UI]);
    back_in_the_ui_mode(&f.t.display);
    f.no_display_set();
}

/// A next file that wants another output takes one mode change, straight from the last
/// one's: opened over it, or after its end.
#[test]
fn another_output_takes_one_mode_change() {
    let mut f = Follow::new(LONG, |b| b.other = Some(at_24()));
    f.open("one.mkv");
    let ev = f.open("other.mkv");
    assert!(ev.contains(&PlayerEvent::ModeChanged), "{ev:?}");
    assert_eq!(f.modesets(), [FILM, FILM_24]);
    let d = f.t.p.status().display.expect("the display as set");
    assert_eq!(d.refresh_millihertz, 24000);
    f.nothing_was_held();

    let mut f = Follow::new(SHORT, |b| b.other = Some(at_24()));
    f.followed("one.mkv");
    f.t.p.open(Path::new("other.mkv"));
    f.t.ended(Duration::from_secs(20));
    assert_eq!(f.modesets(), [FILM, FILM_24, UI]);
    f.nothing_was_held();
}

/// An episode plays out and the next one starts by itself: the output is still there after
/// `Ended`, the status says so, and the next file takes it without a mode change. A file
/// nobody said is followed ends as ever: the UI mode back before its `Ended`.
#[test]
fn a_followed_file_s_end_keeps_the_output_for_the_next() {
    let mut f = Follow::new(SHORT, |_| {});
    f.followed("one.mkv");
    assert_eq!(f.t.display.output().mode, modes()[3]);
    let st = f.t.p.status();
    assert_eq!(st.state, PlayerState::Ended);
    let d = st.display.expect("the display is still set");
    assert_eq!(d.refresh_millihertz, 23976);
    assert!(st.output.is_some());
    // the second isn't followed: each open starts without
    f.t.p.open(Path::new("two.mkv"));
    let ev = events_until(&f.t.rx, &PlayerEvent::Ended, Duration::from_secs(20));
    let want = [
        PlayerEvent::Opening,
        PlayerEvent::Started,
        PlayerEvent::Ended,
    ];
    assert_eq!(ev, want);
    back_in_the_ui_mode(&f.t.display);
    assert_eq!(f.modesets(), [FILM, UI]);
    f.no_display_set();
    f.nothing_was_held();
    // said, then taken back: as never said
    f.t.p.open(Path::new("three.mkv"));
    f.t.p.set_followed(true);
    f.t.p.set_followed(false);
    f.t.ended(Duration::from_secs(20));
    back_in_the_ui_mode(&f.t.display);
    assert_eq!(f.modesets(), [FILM, UI, FILM, UI]);
}

/// While the next file opens, the status names the display the last one left, and no output
/// of the new file's yet; a new TV then gives the UI mode back at once, the status with it,
/// and the file sets its output from there.
#[test]
fn the_status_is_true_while_the_next_file_opens() {
    let hang = Arc::new(FakeHang::new(2));
    let h = hang.clone();
    let mut f = Follow::new(LONG, move |b| b.hang = Some(h));
    f.open("one.mkv");
    f.t.p.open(Path::new("two.mkv"));
    assert!(wait_until(|| hang.entered.load(Ordering::SeqCst)));
    let st = f.t.p.status();
    assert_eq!((st.state, st.opened), (PlayerState::Opening, 2));
    let d = st.display.expect("the kept display");
    assert_eq!(d.refresh_millihertz, 23976);
    assert_eq!(st.output, None);
    new_tv(&f);
    f.no_display_set();
    hang.release();
    let ev = events_until(&f.t.rx, &PlayerEvent::Started, Duration::from_secs(10));
    assert_eq!(ev.last(), Some(&PlayerEvent::Started), "{ev:?}");
    assert_eq!(f.modesets(), [FILM, UI, FILM]);
    assert!(f.t.p.status().output.is_some());
}

/// Another TV with the same modes: the display goes to its UI mode by itself.
fn new_tv(f: &Follow) {
    f.t.fake.lock().unwrap().sink = FakeSink {
        modes: modes(),
        edid: Some(vec![1; 128]),
        ..FakeSink::default()
    };
    assert!(matches!(
        f.t.display.hotplug().expect("the hot-plug"),
        Hotplug::NewSink { switched: true, .. }
    ));
    back_in_the_ui_mode(&f.t.display);
}

#[test]
fn a_new_tv_ends_the_hold() {
    let mut f = Follow::new(SHORT, |_| {});
    f.followed("one.mkv");
    new_tv(&f);
    f.no_display_set();
    // the UI hears that the output changed, once the hold's time is up
    let ev = events_until(&f.t.rx, &PlayerEvent::ModeChanged, Duration::from_secs(5));
    assert_eq!(ev, [PlayerEvent::ModeChanged]);
    assert_eq!(f.modesets(), [FILM, UI]);
    f.t.p.open(Path::new("two.mkv"));
    f.t.ended(Duration::from_secs(20));
    assert_eq!(f.modesets(), [FILM, UI, FILM, UI]);
}

/// No file follows after all: the UI mode comes back after the hold, told by itself, and the
/// control thread sleeps again.
#[test]
fn the_hold_ends_after_half_a_second() {
    let mut f = Follow::new(SHORT, |_| {});
    f.followed("one.mkv");
    let t0 = Instant::now();
    let ev = events_until(&f.t.rx, &PlayerEvent::ModeChanged, Duration::from_secs(5));
    let took = t0.elapsed();
    assert_eq!(ev, [PlayerEvent::ModeChanged]);
    assert!(took >= HOLD - Duration::from_millis(100), "{took:?}");
    assert!(took < HOLD + Duration::from_secs(1), "{took:?}");
    back_in_the_ui_mode(&f.t.display);
    assert!(!f.t.display.output_held());
    assert_eq!(f.modesets(), [FILM, UI]);
    assert_eq!(f.t.p.status().state, PlayerState::Ended);
    f.no_display_set();
    std::thread::sleep(Duration::from_millis(50));
    let before = f.t.p.turns();
    std::thread::sleep(HOLD + Duration::from_millis(100));
    assert_eq!(f.t.p.turns(), before, "nothing held, nothing to wake for");
    // a file opened later is opened from the UI
    f.t.p.open(Path::new("two.mkv"));
    f.t.ended(Duration::from_secs(20));
    assert_eq!(f.modesets(), [FILM, UI, FILM, UI]);
}

#[test]
fn a_stop_or_the_player_s_end_ends_the_hold_at_once() {
    let mut f = Follow::new(SHORT, |_| {});
    f.followed("one.mkv");
    let t0 = Instant::now();
    f.t.p.stop();
    let ev = events_until(&f.t.rx, &PlayerEvent::ModeChanged, Duration::from_secs(5));
    assert!(t0.elapsed() < HOLD / 2, "{:?}", t0.elapsed());
    // the file ended before: no `Stopped` for it
    assert_eq!(ev, [PlayerEvent::ModeChanged]);
    back_in_the_ui_mode(&f.t.display);
    f.no_display_set();
    assert_eq!(f.modesets(), [FILM, UI]);

    f.followed("two.mkv");
    let t0 = Instant::now();
    let Test {
        p, display, fake, ..
    } = f.t;
    drop(p);
    assert!(t0.elapsed() < HOLD / 2, "{:?}", t0.elapsed());
    back_in_the_ui_mode(&display);
    assert_eq!(modesets(&fake), [FILM, UI, FILM, UI]);
}

/// A next file that can't be opened, or not played, gives the kept output back: the UI mode
/// is there before its `Failed`.
#[test]
fn a_failed_open_restores_the_ui() {
    for (name, kind) in [
        ("bad.broken", FailureKind::NotMedia),
        ("film.sup", FailureKind::NoVideo),
    ] {
        for playing in [false, true] {
            let mut f = Follow::new(if playing { LONG } else { SHORT }, |_| {});
            if playing {
                f.open("one.mkv");
            } else {
                f.followed("one.mkv");
            }
            f.t.p.open(Path::new(name));
            let ev = events_until(&f.t.rx, &PlayerEvent::Ended, Duration::from_secs(10));
            back_in_the_ui_mode(&f.t.display);
            assert_eq!(ev.len(), 2, "{name}: {ev:?}");
            assert_eq!(ev[0], PlayerEvent::Opening);
            assert!(
                matches!(&ev[1], PlayerEvent::Failed(e) if e.kind == kind),
                "{name}: {ev:?}"
            );
            assert!(!f.t.display.output_held());
            f.no_display_set();
            // and no hold is left to end
            std::thread::sleep(HOLD + Duration::from_millis(100));
            assert_eq!(f.modesets(), [FILM, UI], "{name}");
            assert!(f.t.rx.try_recv().is_err(), "{name}");
        }
    }
}

/// The next file's mode refused: the fallback is the one from the UI mode.
#[test]
fn a_refused_mode_falls_back_from_a_kept_output() {
    let mut f = Follow::new(LONG, |b| b.other = Some(at_24()));
    f.t.fake.lock().unwrap().refuse_modes.push(FILM_24);
    f.open("one.mkv");
    let ev = f.open("other.mkv");
    assert!(
        ev.iter()
            .any(|e| matches!(e, PlayerEvent::Fallback(_, Fallback::UiMode))),
        "{ev:?}"
    );
    back_in_the_ui_mode(&f.t.display);
    assert_eq!(f.modesets(), [FILM, UI]);
    let d = f.t.p.status().display.expect("the display as set");
    assert_eq!(d.refresh_millihertz, 60000);
}

/// HDR files: the same metadata keeps the TV in HDR from one to the next without a change;
/// other metadata takes one, the output off and on for it, as vc4 needs.
#[test]
fn hdr_files_follow_each_other_in_hdr() {
    let mut f = Follow::new(LONG, |b| {
        b.dynamic = Dynamic::Hdr10;
        b.other = Some(FakeOther {
            rate: FrameRate::new(24000, 1001),
            dynamic: Dynamic::Hdr10,
            light: Some(ContentLight {
                max_cll: 600,
                max_fall: 120,
            }),
            size: (1920, 1080),
        });
    });
    let blob = |f: &Follow| {
        let st = f.t.fake.lock().unwrap();
        st.last_value(CONNECTOR, prop::HDR_OUTPUT_METADATA)
    };
    f.open("one.mkv");
    let first = blob(&f);
    assert!(first.is_some_and(|b| b != 0));
    f.open("two.mkv");
    assert_eq!((f.modesets(), blob(&f)), (vec![FILM], first));
    let ev = f.open("other.mkv");
    assert!(ev.contains(&PlayerEvent::ModeChanged), "{ev:?}");
    assert_eq!(f.modesets(), [FILM, FILM]);
    assert_ne!(blob(&f), first);
    let out = f.t.display.output();
    assert_eq!(out.dynamic, Dynamic::Hdr10);
    assert_eq!(out.hdr.map(|h| (h.max_cll, h.max_fall)), Some((600, 120)));
    let st = f.t.fake.lock().unwrap();
    let off = (CRTC, prop::ACTIVE, 0);
    assert_eq!(
        st.commits.iter().filter(|(c, _)| c.contains(&off)).count(),
        1
    );
}

/// The refresh rate left alone: a file stays in the UI's mode, not in the size the last file
/// was matched to.
#[test]
fn with_the_rate_left_alone_the_next_file_goes_by_the_ui_s_mode() {
    let uhd_ui = vec![
        mode(3840, 2160, 594000, 4400, 2250, true),
        mode(1920, 1080, 148500, 2200, 1125, false),
    ];
    let s = Settings {
        mode_switch: false,
        match_resolution: true,
        ..settings()
    };
    let mut f = Follow::with(LONG, s, uhd_ui, |b| {
        b.other = Some(FakeOther {
            size: (3840, 2160),
            ..at_24()
        });
    });
    f.open("one.mkv");
    f.open("other.mkv");
    assert_eq!(f.modesets(), [UI, (3840, 2160, 594000)]);
}

/// A decoder left behind at an open over its file: the UI mode comes back and the core hears
/// of it before the next file, as at any end.
#[test]
fn a_decoder_left_behind_keeps_nothing() {
    let hang = Arc::new(FakeHang::new(2));
    let h = hang.clone();
    let mut f = Follow::new(24 * 600, move |b| b.hang = Some(h));
    f.open("one.mkv");
    f.t.p.seek(30.0, false);
    assert!(wait_until(|| hang.entered.load(Ordering::SeqCst)));
    let ev = f.open("next.mkv");
    let at = |e: &PlayerEvent| ev.iter().position(|x| x == e);
    assert!(ev.contains(&PlayerEvent::LeftBehind), "{ev:?}");
    assert!(
        at(&PlayerEvent::LeftBehind) < at(&PlayerEvent::Opening),
        "{ev:?}"
    );
    assert_eq!(f.modesets(), [FILM, UI, FILM]);
    hang.release();
}

/// The sound between two files in the same output: the PCM closed, then opened again.
#[test]
fn the_pcm_closes_and_opens_between_the_files() {
    let mut t = Test::with_audio(24, 24, FakeAudio::truehd);
    t.p.open(Path::new("one.mkv"));
    t.p.set_followed(true);
    t.ended(Duration::from_secs(15));
    assert!(t.display.output_held());
    assert_eq!(t.audio().pcm().open_now, 0, "closed by the file's end");
    t.p.open(Path::new("two.mkv"));
    t.ended(Duration::from_secs(15));
    assert_eq!(modesets(&t.fake), [FILM, UI]);
    let pcm = t.audio().pcm();
    assert_eq!((pcm.opens, pcm.most_open, pcm.open_now), (2, 1, 0));
    assert_eq!(pcm.outputs[0], pcm.outputs[1]);
    assert_eq!(pcm.empty_starts, 0);
}
