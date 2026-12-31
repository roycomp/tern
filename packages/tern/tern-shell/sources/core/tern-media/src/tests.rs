// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The player's threads against the fake backend and the fake display: open, the mode
//! switch, playing to the end, seeking, pausing, stopping and failing, each ending with the
//! screen back in the UI mode. Without audio the fake display's clock is virtual (it
//! advances one refresh per event), so those check the hand-offs and the bookkeeping. With
//! audio it follows the system clock, because the audio thread sleeps in real time and the
//! virtual PCM plays by the display's clock. On either clock a loaded machine makes the
//! presenter drop frames now and then (on the virtual one whenever the decoder thread is
//! slower than the presenter in real time): a test that checks what went up with which frame
//! goes by the frames that went up ([`frames_up`]), not by counting commits.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tern_core::audio::{NotPassed, PassRefusal, Playable};
use tern_core::chapters::{Chapter, ChapterStep};
use tern_core::iec61937::{self, Codec};
use tern_core::mode::{FrameRate, ModeKey, ModeTiming, TYPE_PREFERRED};
use tern_core::noise::{IdleNoise, NOISE_SEED, NoiseFormat, PcmIdle};
use tern_core::pcm::{Downmix, Layout};
use tern_core::settings::{IdleFill, KeepAlive, Settings};
use tern_core::status::{
    AudioDelivery, Conversion, Decoding, Dynamic, PlayerControl, PlayerEvent, PlayerState,
    SoftwareDecoding, TrackKind, TrackRefusal,
};
use tern_core::subtitle::Selection;
use tern_display::fake::{FakeDevice, FakeState};
use tern_display::{Display, DisplayConfig};

use crate::Player;
use crate::fake::{Chunk, FakeAudio, FakeBackend, FakeHang, FakePcm, FakePcmState, FlushHold};
use crate::soft::CatchUp;

fn mode(w: u16, h: u16, clock_khz: u32, htotal: u16, vtotal: u16, preferred: bool) -> ModeTiming {
    let mut m = ModeTiming {
        clock_khz,
        hdisplay: w,
        hsync_start: w + 8,
        hsync_end: w + 16,
        htotal,
        vdisplay: h,
        vsync_start: h + 4,
        vsync_end: h + 9,
        vtotal,
        type_: if preferred {
            TYPE_PREFERRED | 0x40
        } else {
            0x40
        },
        name: format!("{w}x{h}"),
        ..Default::default()
    };
    m.vrefresh = (m.refresh_millihertz() + 500) / 1000;
    m
}

fn modes() -> Vec<ModeTiming> {
    vec![
        mode(1920, 1080, 148500, 2200, 1125, true),
        mode(1920, 1080, 148352, 2200, 1125, false),
        mode(1920, 1080, 74250, 2750, 1125, false),
        mode(1920, 1080, 74176, 2750, 1125, false),
        mode(3840, 2160, 594000, 4400, 2250, false),
        mode(3840, 2160, 296703, 5500, 2250, false),
    ]
}

/// The tests' settings. Catch-up off: on the fake display's virtual clock (which jumps a
/// refresh whenever the presenter has no frame) a software decoder looks late whenever its
/// thread is slower in real time; the tests on the system clock turn it on.
fn settings() -> Settings {
    Settings {
        settle: Duration::ZERO,
        catch_up: false,
        ..Settings::default()
    }
}

/// The tests' settings with TrueHD idling on pause bursts, the fill the tests that take it
/// were written for (the default until empty MAT frames became it, 2026-12-14): their wire
/// reader knows the fake's bursts by the time written in them, which an empty MAT frame
/// doesn't carry, and a lead-in on pause bursts is whole runs of 64 frames, not whole frames.
fn on_pause_bursts() -> Settings {
    Settings {
        audio_idle_truehd: IdleFill::PauseBursts,
        ..settings()
    }
}

fn setup(
    frames: u32,
) -> (
    Player,
    Arc<Display>,
    Arc<FakeBackend>,
    Receiver<PlayerEvent>,
) {
    let t = Test::new(frames, false, |_, _| {});
    (t.p, t.display, t.backend, t.rx)
}

/// A player on the fake display and backend, with the parts a test looks into.
struct Test {
    p: Player,
    display: Arc<Display>,
    fake: Arc<Mutex<FakeState>>,
    backend: Arc<FakeBackend>,
    rx: Receiver<PlayerEvent>,
}

type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

impl Test {
    /// A 23.976 fps file of `frames`; `real_time` runs the display's clock with the system's;
    /// `edit` changes the backend (its audio gets the display's clock).
    fn new(frames: u32, real_time: bool, edit: impl FnOnce(&mut FakeBackend, Clock)) -> Self {
        Test::new_with(frames, real_time, settings(), edit)
    }

    fn new_with(
        frames: u32,
        real_time: bool,
        s: Settings,
        edit: impl FnOnce(&mut FakeBackend, Clock),
    ) -> Self {
        let (dev, fake) = FakeDevice::pi5(modes(), 0, None);
        if real_time {
            fake.lock().unwrap().follow_real_time();
        }
        let display = Arc::new(
            Display::with_device(Box::new(dev), DisplayConfig::from_settings(&s))
                .expect("the fake display opens"),
        );
        let mut backend = FakeBackend::new(frames, FrameRate::new(24000, 1001));
        let d = display.clone();
        edit(&mut backend, Arc::new(move || d.now_us()));
        let backend = Arc::new(backend);
        let (tx, rx) = mpsc::channel();
        let p = Player::new(backend.clone(), display.clone(), s, tx).expect("the player starts");
        Test {
            p,
            display,
            fake,
            backend,
            rx,
        }
    }

    /// With audio from `make`, on a real-time clock.
    fn with_audio(frames: u32, gop: u32, make: impl FnOnce(Clock) -> FakeAudio) -> Self {
        Test::new(frames, true, |b, clock| {
            b.gop = gop;
            b.audio = Some(make(clock));
        })
    }

    /// [`Test::with_audio`] with TrueHD idling on pause bursts ([`on_pause_bursts`]).
    fn with_audio_on_pause_bursts(
        frames: u32,
        gop: u32,
        make: impl FnOnce(Clock) -> FakeAudio,
    ) -> Self {
        Test::new_with(frames, true, on_pause_bursts(), |b, clock| {
            b.gop = gop;
            b.audio = Some(make(clock));
        })
    }

    fn audio(&self) -> &FakeAudio {
        self.backend.audio.as_ref().expect("a test with audio")
    }

    fn started(&mut self, name: &str) {
        self.p.open(Path::new(name));
        let ev = events_until(&self.rx, &PlayerEvent::Started, Duration::from_secs(10));
        assert!(ev.contains(&PlayerEvent::Started), "{ev:?}");
    }

    fn ended(&self, timeout: Duration) {
        let ev = events_until(&self.rx, &PlayerEvent::Ended, timeout);
        assert_eq!(ev.last(), Some(&PlayerEvent::Ended), "{ev:?}");
    }
}

/// Events until `last` (or a failure), at most `timeout`.
fn events_until(
    rx: &Receiver<PlayerEvent>,
    last: &PlayerEvent,
    timeout: Duration,
) -> Vec<PlayerEvent> {
    let end = Instant::now() + timeout;
    let mut got = Vec::new();
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(e) => {
                let stop = &e == last || matches!(e, PlayerEvent::Failed(_));
                got.push(e);
                if stop {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    got
}

fn wait_for(p: &Player, what: impl Fn(&tern_core::status::PlayerStatus) -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if what(&p.status()) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    false
}

/// Plays to the end, watching the published position against the system clock: the
/// largest difference between how far the position moved and how much time passed, from one
/// published position to the next while playing (a jump of the clock at a handover between
/// the audio and the system clock shows here).
fn clock_jump_until_the_end(p: &Player, timeout: Duration) -> Duration {
    let end = Instant::now() + timeout;
    let mut last: Option<(Instant, Duration)> = None;
    let mut worst = Duration::ZERO;
    while Instant::now() < end {
        let st = p.status();
        if st.state == PlayerState::Ended {
            break;
        }
        let now = Instant::now();
        match last {
            _ if st.state != PlayerState::Playing => last = None,
            Some((_, pos)) if pos == st.position => {}
            Some((at, pos)) => {
                let moved = st.position.saturating_sub(pos);
                let passed = now - at;
                worst = worst.max(moved.abs_diff(passed));
                last = Some((now, st.position));
            }
            None => last = Some((now, st.position)),
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    worst
}

fn back_in_the_ui_mode(display: &Display) {
    let out = display.output();
    assert_eq!(out.mode, modes()[0], "the UI mode again");
    assert_eq!(out.dynamic, Dynamic::Sdr);
}

#[test]
fn plays_to_the_end_in_the_matching_mode_and_restores_the_screen() {
    let (mut p, display, _backend, rx) = setup(48);
    p.open(Path::new("film.mkv"));
    let events = events_until(&rx, &PlayerEvent::Ended, Duration::from_secs(20));
    assert!(events.contains(&PlayerEvent::ModeChanged), "{events:?}");
    assert!(events.contains(&PlayerEvent::Started), "{events:?}");
    assert_eq!(events.last(), Some(&PlayerEvent::Ended), "{events:?}");
    let st = p.status();
    assert_eq!(st.state, PlayerState::Ended);
    let v = st.video.expect("video info");
    assert_eq!(v.frame_rate, (24000, 1001));
    // every frame after the first (which went up with the modeset) is shown or dropped
    assert_eq!(
        st.counters.shown + st.counters.dropped,
        47,
        "{:?}",
        st.counters
    );
    assert_eq!(st.audio.map(|a| a.passthrough), Some(false));
    back_in_the_ui_mode(&display);
    drop(p);
}

/// The Pi on 2026-12-12: a 1920x1080 file played at 3840x2160@23.976, the TV's preferred
/// resolution. With resolution matching it plays at 1080p23.976, and the UI mode comes back.
#[test]
fn a_1080p_file_plays_at_1080p_on_a_2160p_ui() {
    let uhd_ui = vec![
        mode(3840, 2160, 594000, 4400, 2250, true),
        mode(3840, 2160, 296703, 5500, 2250, false),
        mode(1920, 1080, 148500, 2200, 1125, false),
        mode(1920, 1080, 74176, 2750, 1125, false),
    ];
    for (matching, want) in [(true, (1920, 1080)), (false, (3840, 2160))] {
        let s = Settings {
            match_resolution: matching,
            ..settings()
        };
        let (dev, _fake) = FakeDevice::pi5(uhd_ui.clone(), 0, None);
        let display = Arc::new(
            Display::with_device(Box::new(dev), DisplayConfig::from_settings(&s))
                .expect("the fake display opens"),
        );
        let backend = Arc::new(FakeBackend::new(24 * 3600, FrameRate::new(24000, 1001)));
        let (tx, rx) = mpsc::channel();
        let mut p = Player::new(backend, display.clone(), s, tx).expect("the player starts");
        p.open(Path::new("film.mkv"));
        let started = events_until(&rx, &PlayerEvent::Started, Duration::from_secs(10));
        assert!(started.contains(&PlayerEvent::Started), "{started:?}");
        let d = p.status().display.expect("the display as set");
        assert_eq!(
            (d.width, d.height, d.refresh_millihertz),
            (want.0, want.1, 23976),
            "matching {matching}"
        );
        assert_eq!(
            d.mode_match,
            if matching {
                "exact, content size"
            } else {
                "exact"
            }
        );
        p.stop();
        assert!(wait_for(&p, |s| s.state == PlayerState::Idle));
        assert_eq!(display.output().mode, uhd_ui[0], "the UI mode again");
    }
}

/// The settings screen's changes reach the next file, not the one playing: resolution
/// matching off, then a mode switched off.
#[test]
fn settings_given_between_files_apply_to_the_next() {
    let uhd_ui = vec![
        mode(3840, 2160, 594000, 4400, 2250, true),
        mode(3840, 2160, 296703, 5500, 2250, false),
        mode(1920, 1080, 148500, 2200, 1125, false),
        mode(1920, 1080, 74176, 2750, 1125, false),
    ];
    let s = settings();
    let (dev, _fake) = FakeDevice::pi5(uhd_ui.clone(), 0, None);
    let display = Arc::new(
        Display::with_device(Box::new(dev), DisplayConfig::from_settings(&s))
            .expect("the fake display opens"),
    );
    let backend = Arc::new(FakeBackend::new(24 * 3600, FrameRate::new(24000, 1001)));
    let (tx, rx) = mpsc::channel();
    let mut p = Player::new(backend, display.clone(), s.clone(), tx).expect("the player starts");
    let last_match = std::cell::RefCell::new(String::new());
    let play = |p: &mut Player| {
        p.open(Path::new("film.mkv"));
        let started = events_until(&rx, &PlayerEvent::Started, Duration::from_secs(10));
        assert!(started.contains(&PlayerEvent::Started), "{started:?}");
        let d = p.status().display.expect("the display as set");
        last_match.replace(d.mode_match.clone());
        p.stop();
        assert!(wait_for(p, |s| s.state == PlayerState::Idle));
        (d.width, d.height, d.refresh_millihertz)
    };
    assert_eq!(play(&mut p), (1920, 1080, 23976), "matching, as started");
    p.configure(&Settings {
        match_resolution: false,
        ..s.clone()
    });
    assert_eq!(play(&mut p), (3840, 2160, 23976), "matching off");
    let off = ModeKey::of(&uhd_ui[3]).expect("1080p23.976");
    p.configure(&Settings {
        modes_off: vec![off],
        ..s.clone()
    });
    assert_eq!(
        play(&mut p),
        (3840, 2160, 23976),
        "1080p23.976 switched off: the other size at the exact rate"
    );
    // every mode at the film's rate switched off: the UI mode, not a failure
    let rate_modes = [&uhd_ui[1], &uhd_ui[3]]
        .map(|m| ModeKey::of(m).expect("a 23.976 mode"))
        .to_vec();
    p.configure(&Settings {
        modes_off: rate_modes,
        ..s.clone()
    });
    assert_eq!(
        play(&mut p),
        (3840, 2160, 60000),
        "nothing suitable left: the mode the screen is in"
    );
    // the refresh rate not adjusted: resolution matching alone takes 1080p at the UI's
    // 60 Hz; with it off too, the UI mode
    p.configure(&Settings {
        mode_switch: false,
        ..s.clone()
    });
    assert_eq!(play(&mut p), (1920, 1080, 60000), "matching alone");
    assert_eq!(*last_match.borrow(), "content size, refresh rate kept");
    p.configure(&Settings {
        mode_switch: false,
        match_resolution: false,
        ..s.clone()
    });
    assert_eq!(play(&mut p), (3840, 2160, 60000), "neither");
    p.configure(&s);
    assert_eq!(play(&mut p), (1920, 1080, 23976), "all modes again");
    assert_eq!(display.output().mode, uhd_ui[0], "the UI mode again");
}

#[test]
fn a_seek_reopens_the_decoder_and_plays_on_from_the_target() {
    let (mut p, display, backend, rx) = setup(24 * 3600);
    p.open(Path::new("long.mkv"));
    let started = events_until(&rx, &PlayerEvent::Started, Duration::from_secs(10));
    assert!(started.contains(&PlayerEvent::Started), "{started:?}");
    // near the end, so the rest plays quickly on the virtual clock
    p.seek(3590.0, false);
    assert!(
        wait_for(&p, |s| s.position >= Duration::from_secs(3590)),
        "position after the seek: {:?}",
        p.status().position
    );
    let events = events_until(&rx, &PlayerEvent::Ended, Duration::from_secs(30));
    assert_eq!(events.last(), Some(&PlayerEvent::Ended), "{events:?}");
    assert_eq!(
        backend.decoders.load(Ordering::Relaxed),
        2,
        "opened once, reopened for the seek"
    );
    let st = p.status();
    assert!(
        st.counters.shown < 24 * 60,
        "most of the file was skipped: {:?}",
        st.counters
    );
    back_in_the_ui_mode(&display);
}

fn near(position: Duration, secs: u64) -> bool {
    position.abs_diff(Duration::from_secs(secs)) < Duration::from_millis(100)
}

/// A file without chapters: the setting's step each way, told in the status; on does nothing
/// with less than a step left, back stops at the file's start.
#[test]
fn without_chapters_a_step_is_the_setting_s() {
    let s = Settings {
        step_without_chapters: Duration::from_secs(120),
        ..settings()
    };
    let mut t = Test::new_with(24 * 900, false, s, |_, _| {});
    t.started("plain.mkv");
    assert_eq!(t.p.status().step_without_chapters, Duration::from_secs(120));
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    // from the start, however far a busy machine let it play before the pause
    t.p.seek(0.0, false);
    assert!(wait_for(&t.p, |s| near(s.position, 0)));
    for (step, to) in [
        (ChapterStep::Next, 120),
        (ChapterStep::Next, 240),
        (ChapterStep::Previous, 120),
    ] {
        t.p.chapter(step);
        assert!(
            wait_for(&t.p, |s| near(s.position, to)),
            "{:?}",
            t.p.status().position
        );
    }
    // 900 s: from 800 s on stays (a step to the last second would make the next 779 s)
    t.p.seek(800.0, false);
    assert!(wait_for(&t.p, |s| near(s.position, 800)));
    t.p.chapter(ChapterStep::Next);
    t.p.chapter(ChapterStep::Previous);
    assert!(
        wait_for(&t.p, |s| near(s.position, 680)),
        "{:?}",
        t.p.status().position
    );
    t.p.seek(50.0, false);
    assert!(wait_for(&t.p, |s| near(s.position, 50)));
    t.p.chapter(ChapterStep::Previous);
    assert!(
        wait_for(&t.p, |s| near(s.position, 0)),
        "{:?}",
        t.p.status().position
    );
}

/// Down from the first chapter's start goes to the file's, however late that chapter starts.
#[test]
fn down_reaches_the_start_past_a_late_first_chapter() {
    let mut t = Test::new(24 * 900, false, |b, _| {
        b.chapters = [300, 600]
            .map(|s| Chapter {
                start: Duration::from_secs(s),
                title: String::new(),
            })
            .into();
    });
    t.started("film.mkv");
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    t.p.seek(620.0, false);
    assert!(wait_for(&t.p, |s| near(s.position, 620)));
    for to in [600, 300, 0] {
        t.p.chapter(ChapterStep::Previous);
        assert!(
            wait_for(&t.p, |s| near(s.position, to)),
            "{to}: {:?}",
            t.p.status().position
        );
    }
}

#[test]
fn up_and_down_move_between_chapters() {
    let mut t = Test::new(24 * 600, false, |b, _| {
        // listed out of order and one twice, as a container may
        let mut list: Vec<Chapter> = [240, 0, 120, 360, 480, 120]
            .iter()
            .map(|&s| Chapter {
                start: Duration::from_secs(s),
                title: format!("at {s}"),
            })
            .collect();
        list.swap(0, 3);
        b.chapters = list;
    });
    t.started("chapters.mkv");
    assert_eq!(t.p.status().chapters.len(), 5, "in order, once each");
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    t.p.chapter(ChapterStep::Next);
    assert!(
        wait_for(&t.p, |s| near(s.position, 120)),
        "{:?}",
        t.p.status().position
    );
    t.p.chapter(ChapterStep::Next);
    assert!(
        wait_for(&t.p, |s| near(s.position, 240)),
        "{:?}",
        t.p.status().position
    );
    // just after a chapter's start: to the one before
    t.p.chapter(ChapterStep::Previous);
    assert!(
        wait_for(&t.p, |s| near(s.position, 120)),
        "{:?}",
        t.p.status().position
    );
    let status = t.p.status();
    assert_eq!(
        tern_core::chapters::label(&status.chapters, status.position).as_deref(),
        Some("Chapter 2/5 · at 120")
    );
    t.p.stop();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Idle));
    back_in_the_ui_mode(&t.display);
}

#[test]
fn a_chapter_in_the_files_last_second_is_not_jumped_to() {
    // a 600.6 s file; seeks stop a second before the end, before its last chapter at 600 s
    let mut t = Test::new(24 * 600, false, |b, _| {
        b.chapters = [0, 300, 600]
            .iter()
            .map(|&s| Chapter {
                start: Duration::from_secs(s),
                title: String::new(),
            })
            .collect();
    });
    t.started("credits.mkv");
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    t.p.seek(400.0, false);
    assert!(wait_for(&t.p, |s| near(s.position, 400)));
    let decoders = t.backend.decoders.load(Ordering::Relaxed);
    // Up stays (it went to the last second, short of the chapter, each time); Down restarts
    // the second chapter: one seek in all
    t.p.chapter(ChapterStep::Next);
    t.p.chapter(ChapterStep::Previous);
    assert!(
        wait_for(&t.p, |s| near(s.position, 300)),
        "{:?}",
        t.p.status().position
    );
    assert_eq!(
        t.backend.decoders.load(Ordering::Relaxed),
        decoders + 1,
        "one seek, not two"
    );
    t.p.stop();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Idle));
    back_in_the_ui_mode(&t.display);
}

#[test]
fn without_chapters_up_and_down_seek_five_minutes() {
    let (mut p, _display, _backend, rx) = setup(24 * 600);
    p.open(Path::new("plain.mkv"));
    let started = events_until(&rx, &PlayerEvent::Started, Duration::from_secs(10));
    assert!(started.contains(&PlayerEvent::Started), "{started:?}");
    p.pause();
    assert!(wait_for(&p, |s| s.state == PlayerState::Paused));
    p.seek(200.0, false);
    assert!(wait_for(&p, |s| near(s.position, 200)));
    p.chapter(ChapterStep::Next);
    assert!(
        wait_for(&p, |s| near(s.position, 500)),
        "{:?}",
        p.status().position
    );
    p.chapter(ChapterStep::Previous);
    assert!(
        wait_for(&p, |s| near(s.position, 200)),
        "{:?}",
        p.status().position
    );
}

/// A seek empties the queues before it asks the demuxer, so nothing of the new position is
/// among what it throws away. The fake holds the control thread at its first drop until the
/// demuxer has read 1.5 s past the target (a seek that asked first has the new position's
/// packets and frames queued by then) or half a second passed; playing, then paused.
#[test]
fn a_seek_throws_away_nothing_of_its_own_position() {
    for paused in [false, true] {
        let hold = Arc::new(FlushHold::default());
        let h = hold.clone();
        let mut t = Test::new(24 * 40, true, move |b, clock| {
            b.gop = 24;
            b.audio = Some(FakeAudio::ac3(clock));
            b.flush_hold = Some(h);
        });
        t.started("film.mkv");
        assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(300)));
        if paused {
            t.p.pause();
            assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
        }
        // from the key frame at 29.03 s; what was read before the seek ends near 5 s
        hold.arm(31_500_000);
        t.p.seek(30.0, false);
        assert!(
            wait_for(&t.p, |s| s.position >= Duration::from_millis(29_900)),
            "paused {paused}: {:?}",
            t.p.status().position
        );
        if paused {
            t.p.play();
        }
        assert!(wait_for(&t.p, |s| s.position >= Duration::from_secs(31)));
        assert_eq!(hold.holds.load(Ordering::SeqCst), 1, "held in the seek");
        let own: Vec<i64> = hold
            .thrown()
            .into_iter()
            .filter(|&pts| pts >= 29_000_000)
            .collect();
        assert!(own.is_empty(), "paused {paused}: thrown away: {own:?}");
        // the sound from the packet under the first frame (29.988 s) on, without a gap
        let audio: Vec<i64> = t
            .audio()
            .pcm()
            .packed
            .iter()
            .copied()
            .filter(|&pts| pts >= 29_000_000)
            .collect();
        assert_eq!(audio.first(), Some(&29_984_000), "paused {paused}");
        assert!(
            audio.len() > 30 && audio.windows(2).all(|w| w[1] - w[0] == 32_000),
            "paused {paused}: {audio:?}"
        );
        t.p.stop();
        assert!(wait_for(&t.p, |s| s.state == PlayerState::Idle));
    }
}

#[test]
fn pause_freezes_the_position_and_stop_restores_the_screen() {
    let (mut p, display, _backend, rx) = setup(24 * 3600 * 10);
    p.open(Path::new("long.mkv"));
    let started = events_until(&rx, &PlayerEvent::Started, Duration::from_secs(10));
    assert!(started.contains(&PlayerEvent::Started), "{started:?}");
    p.pause();
    assert!(wait_for(&p, |s| s.state == PlayerState::Paused));
    std::thread::sleep(Duration::from_millis(300));
    let a = p.status().position;
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(p.status().position, a, "paused");
    p.play();
    assert!(wait_for(&p, |s| s.state == PlayerState::Playing && s.position > a));
    p.stop();
    assert!(wait_for(&p, |s| s.state == PlayerState::Idle));
    back_in_the_ui_mode(&display);
}

/// The position is reported with the display clock's time it was taken at, and whether the
/// clock ran then: while the file plays, the position moves as that time does (a UI
/// interpolates by it); paused, the time goes on and the position stands.
#[test]
fn the_position_comes_with_its_time_and_whether_it_moves() {
    let mut t = Test::new(24 * 600, true, |_, _| {});
    let st = t.p.status();
    assert_eq!(
        (st.position_at, st.advancing),
        (None, false),
        "nothing taken"
    );
    t.started("long.mkv");
    assert!(wait_for(&t.p, |s| s.advancing && s.position > Duration::ZERO));
    let a = t.p.status();
    assert!(wait_for(&t.p, |s| s.position_at > a.position_at));
    let b = t.p.status();
    let (Some(ta), Some(tb)) = (a.position_at, b.position_at) else {
        panic!("taken: {a:?} {b:?}");
    };
    assert!(tb <= Duration::from_micros(t.display.now_us().max(0) as u64));
    let moved = b.position.abs_diff(a.position);
    assert!(
        b.position > a.position && moved.abs_diff(tb - ta) <= Duration::from_millis(1),
        "moved {moved:?} in {:?}",
        tb - ta
    );
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused && !s.advancing));
    let c = t.p.status();
    assert!(wait_for(&t.p, |s| s.position_at > c.position_at));
    let d = t.p.status();
    assert_eq!((d.position, d.advancing), (c.position, false), "paused");
    t.p.play();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing && s.advancing));
    t.p.stop();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Idle));
}

#[test]
fn a_broken_file_fails_without_touching_the_screen() {
    let (mut p, display, _backend, rx) = setup(10);
    p.open(Path::new("bad.broken"));
    let events = events_until(&rx, &PlayerEvent::Ended, Duration::from_secs(10));
    assert!(
        matches!(events.last(), Some(PlayerEvent::Failed(m)) if m.text.contains("invalid data")),
        "{events:?}"
    );
    assert!(matches!(p.status().state, PlayerState::Failed(_)));
    back_in_the_ui_mode(&display);
}

// The audio thread (S1-S3, S6, S8 of the review) and the presenter's and decoder's error
// paths (S4, S5).

#[test]
fn the_audio_drives_the_clock_to_the_end() {
    let mut t = Test::with_audio(48, 24, FakeAudio::ac3);
    t.started("film.mkv");
    t.ended(Duration::from_secs(15));
    let st = t.p.status();
    assert_eq!(
        st.audio
            .as_ref()
            .map(|a| (a.passthrough, a.language.as_str())),
        Some((true, "eng")),
        "{:?}",
        st.audio
    );
    assert_eq!(
        st.counters.shown + st.counters.dropped,
        47,
        "{:?}",
        st.counters
    );
    let pcm = t.audio().pcm();
    assert_eq!((pcm.opens, pcm.empty_starts), (1, 0), "{pcm:?}");
    assert!(pcm.starts >= 1, "{pcm:?}");
    assert_eq!(
        pcm.stream.first(),
        Some(&Chunk::Packet(0)),
        "the audio starts with the video"
    );
    back_in_the_ui_mode(&t.display);
}

/// Passthrough off in the settings: the film's audio is decoded, as stereo LPCM with no ELD
/// (the fake has no sink: a TV in standby), and drives the clock to the end.
#[test]
fn with_passthrough_off_the_audio_is_decoded() {
    let mut t = Test::with_audio(48, 24, FakeAudio::ac3);
    t.p.configure(&Settings {
        passthrough: Vec::new(),
        ..settings()
    });
    t.started("film.mkv");
    t.ended(Duration::from_secs(15));
    let st = t.p.status();
    let audio = st.audio.expect("audio info");
    assert!(!audio.passthrough);
    assert_eq!((audio.wire_rate, audio.wire_channels), (48000, 2));
    assert_eq!(audio.downmix, "5.1 to 2.0");
    assert!(audio.note.contains("passthrough is off"), "{}", audio.note);
    let pcm = t.audio().pcm();
    assert_eq!(pcm.outputs, ["pcm 48000 Hz 2 ch"], "{pcm:?}");
    assert_eq!(pcm.stream.first(), Some(&Chunk::Packet(0)));
    assert_eq!(
        st.counters.shown + st.counters.dropped,
        47,
        "{:?}",
        st.counters
    );
    back_in_the_ui_mode(&t.display);
}

/// Decoded AC-3 opens its decoder without dynamic range compression (the track as mastered);
/// `TERN_AUDIO_DRC` gives FFmpeg's default back. AAC gets no option.
#[test]
fn decoded_ac3_opens_without_drc_unless_asked() {
    let mut t = Test::with_audio(12, 12, FakeAudio::ac3);
    for (drc, options) in [(false, vec!["drc_scale=0"]), (true, vec![])] {
        t.p.configure(&Settings {
            passthrough: Vec::new(),
            audio_drc: drc,
            ..settings()
        });
        t.started("film.mkv");
        t.ended(Duration::from_secs(15));
        assert_eq!(t.audio().pcm().decoder_options, options, "drc {drc}");
    }
    let mut t = Test::with_audio(12, 12, FakeAudio::aac);
    t.started("film.mkv");
    t.ended(Duration::from_secs(15));
    let pcm = t.audio().pcm();
    assert_eq!(pcm.outputs.len(), 1);
    assert!(pcm.decoder_options.is_empty(), "{pcm:?}");
}

/// Only a stream FFmpeg can't decode plays the video silent, saying why.
#[test]
fn an_undecodable_stream_plays_the_video_silent_and_says_why() {
    let mut t = Test::with_audio(48, 24, |c| FakeAudio {
        bitstream: false,
        decodable: false,
        ..FakeAudio::ac3(c)
    });
    t.started("film.mkv");
    t.ended(Duration::from_secs(15));
    let audio = t.p.status().audio.expect("audio info");
    assert_eq!((audio.wire_rate, audio.wire_channels), (0, 0));
    assert!(
        audio.note.starts_with("no sound: ") && audio.note.contains("no decoder"),
        "{}",
        audio.note
    );
    assert_eq!(t.audio().pcm().opens, 0, "no audio device opened");
}

/// An ELD as the HDMI driver gives it: version 2, the speaker allocation, LPCM descriptors.
fn eld_bytes(speakers: u8, sads: &[[u8; 3]]) -> Vec<u8> {
    let mut e = vec![0u8; 20];
    e[0] = 2 << 3;
    e[4] = 3; // name of 3 bytes
    e[5] = (sads.len() as u8) << 4;
    e[7] = speakers;
    e.extend_from_slice(b"AVR");
    for s in sads {
        e.extend_from_slice(s);
    }
    e
}

/// AAC 5.1 on a 5.1 receiver: 6 channels, written in the map ALSA reads back, FFmpeg's FC and
/// LFE swapped into HDMI's order, nothing mixed.
#[test]
fn a_decoded_stream_follows_the_channel_map_read_back() {
    let mut t = Test::new(48, true, |b, clock| {
        b.audio = Some(FakeAudio {
            chmap: Some(vec![3, 4, 8, 7, 5, 6]),
            ..FakeAudio::aac(clock)
        });
        // LPCM 6 ch 32-96 kHz; FL/FR, LFE, FC, RL/RR
        b.eld = Some(eld_bytes(0x0f, &[[0x0d, 0x1f, 0x07]]));
    });
    t.started("film.mkv");
    t.ended(Duration::from_secs(15));
    let audio = t.p.status().audio.expect("audio info");
    assert_eq!(audio.codec, "aac");
    assert_eq!((audio.wire_rate, audio.wire_channels), (48000, 6));
    assert!(
        audio.downmix.is_empty() && audio.note.is_empty(),
        "{audio:?}"
    );
    let pcm = t.audio().pcm();
    assert_eq!(pcm.outputs, ["pcm 48000 Hz 6 ch"]);
    let m = pcm.matrix.clone().expect("a matrix");
    assert!(m.is_reorder(), "{m:?}");
    // FFmpeg's 5.1(side): FL FR FC LFE SL SR; HDMI's slots: FL FR LFE FC RL RR
    assert_eq!(
        m.apply(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]),
        vec![1.0, 2.0, 4.0, 3.0, 5.0, 6.0]
    );
}

/// A PCM that refuses the planned 5.1 (a layout the kernel can't map) is opened once more as
/// stereo; the overlay shows what opened, downmix included.
#[test]
fn a_refused_layout_falls_back_to_stereo() {
    let mut t = Test::new(24, true, |b, clock| {
        b.audio = Some(FakeAudio {
            max_pcm_channels: Some(2),
            ..FakeAudio::aac(clock)
        });
        b.eld = Some(eld_bytes(0x0f, &[[0x0d, 0x1f, 0x07]]));
    });
    t.started("film.mkv");
    t.ended(Duration::from_secs(15));
    let audio = t.p.status().audio.expect("audio info");
    assert_eq!((audio.wire_rate, audio.wire_channels), (48000, 2));
    assert_eq!(audio.downmix, "5.1 to 2.0");
    let pcm = t.audio().pcm();
    assert_eq!(pcm.refused_outputs, ["pcm 48000 Hz 6 ch"]);
    assert_eq!(pcm.outputs, ["pcm 48000 Hz 2 ch"]);
    assert!(
        !pcm.matrix.as_ref().is_some_and(|m| m.is_reorder()),
        "{pcm:?}"
    );
}

/// From one file to the next the output changes between decoded and passed through: each
/// file opens the PCM afresh, after the last one closed it.
#[test]
fn pcm_then_passthrough_then_pcm_across_files() {
    let mut t = Test::with_audio(24, 24, FakeAudio::ac3);
    let off = Settings {
        passthrough: Vec::new(),
        ..settings()
    };
    for (s, passthrough) in [(&off, false), (&settings(), true), (&off, false)] {
        t.p.configure(s);
        t.started("film.mkv");
        t.ended(Duration::from_secs(15));
        let audio = t.p.status().audio.expect("audio info");
        assert_eq!(audio.passthrough, passthrough, "{audio:?}");
    }
    let pcm = t.audio().pcm();
    assert_eq!(
        pcm.outputs,
        [
            "pcm 48000 Hz 2 ch",
            "pass AC3 48000 Hz 2 ch",
            "pcm 48000 Hz 2 ch"
        ]
    );
    assert_eq!((pcm.most_open, pcm.open_now), (1, 0), "{pcm:?}");
    assert_eq!(pcm.empty_starts, 0, "{pcm:?}");
}

/// The decoded path keeps the clock across a seek and a pause as passthrough does.
#[test]
fn a_decoded_stream_keeps_the_clock_across_a_seek_and_a_pause() {
    let mut t = Test::new(24 * 8, true, |b, clock| {
        b.gop = 24;
        b.audio = Some(FakeAudio::aac(clock));
    });
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(300)));
    t.p.seek(4.0, false);
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
        && s.position >= Duration::from_millis(4000)));
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    std::thread::sleep(Duration::from_millis(300));
    let a = t.p.status().position;
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(t.p.status().position, a, "paused");
    t.p.play();
    let jump = clock_jump_until_the_end(&t.p, Duration::from_secs(20));
    t.ended(Duration::from_secs(5));
    assert!(
        jump < Duration::from_millis(80),
        "the clock jumped {jump:?}"
    );
    let pcm = t.audio().pcm();
    assert!(pcm.resets >= 1, "the seek dropped what was queued: {pcm:?}");
    assert!(pcm.hw_pauses >= 1, "{pcm:?}");
    // the audio after the seek starts at the target's key frame, not before
    let after = pcm
        .stream
        .iter()
        .filter_map(|c| match c {
            Chunk::Packet(p) => Some(*p),
            Chunk::Silence(_) => None,
        })
        .find(|&p| p >= 1_000_000);
    assert!(after.is_some_and(|p| p >= 3_900_000), "{after:?}");
}

#[test]
fn without_an_audio_device_the_video_plays_to_the_end() {
    // TrueHD's small packets fill the audio queue at once: nobody may leave it full
    let mut t = Test::with_audio(48, 24, |c| FakeAudio {
        open_fails: true,
        ..FakeAudio::truehd(c)
    });
    t.started("film.mkv");
    t.ended(Duration::from_secs(15));
    let st = t.p.status();
    assert_eq!(st.audio.map(|a| a.passthrough), Some(false));
    assert_eq!(
        st.counters.shown + st.counters.dropped,
        47,
        "{:?}",
        st.counters
    );
}

#[test]
fn when_the_audio_device_fails_the_video_plays_on_to_the_end() {
    let mut t = Test::with_audio(72, 24, FakeAudio::truehd);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(300)));
    t.audio().pcm().fail_at_us = Some(t.display.now_us());
    t.ended(Duration::from_secs(15));
    let st = t.p.status();
    let audio = st.audio.expect("audio info");
    assert!(
        !audio.passthrough && audio.note.contains("failed"),
        "{audio:?}"
    );
    assert_eq!(
        st.counters.shown + st.counters.dropped,
        71,
        "{:?}",
        st.counters
    );
}

#[test]
fn a_seek_drops_the_audio_before_the_target_without_blocking_the_demuxer() {
    // a key frame every 10 s: the decoder reads 8 s of video, and of TrueHD, to reach 8 s
    let mut t = Test::with_audio(24 * 20, 240, FakeAudio::truehd);
    t.started("film.mkv");
    t.p.seek(8.0, false);
    assert!(
        wait_for(&t.p, |s| s.position >= Duration::from_millis(8100)),
        "position after the seek: {:?} ({:?})",
        t.p.status().position,
        t.p.status().state
    );
    t.p.stop();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Idle));
    let pcm = t.audio().pcm();
    let skipped = pcm
        .packed
        .iter()
        .filter(|&&pts| (3_000_000..7_999_000).contains(&pts))
        .count();
    assert_eq!(
        skipped, 0,
        "the audio between the key frame and the target isn't played"
    );
    assert!(pcm.packed.iter().any(|&pts| pts >= 8_000_000));
    assert_eq!(pcm.empty_starts, 0, "{pcm:?}");
}

#[test]
fn after_an_underrun_the_audio_refills_before_it_starts_again() {
    let mut t = Test::with_audio(72, 24, FakeAudio::ac3);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(500)));
    t.audio().pcm().xrun_at_us = Some(t.display.now_us());
    t.ended(Duration::from_secs(15));
    let st = t.p.status();
    assert!(st.counters.audio_underruns >= 1, "{:?}", st.counters);
    assert_eq!(
        st.audio.map(|a| a.passthrough),
        Some(true),
        "the audio went on"
    );
    let pcm = t.audio().pcm();
    assert!(pcm.underruns >= 1 && pcm.recovers >= 1, "{pcm:?}");
    assert_eq!(pcm.empty_starts, 0, "never started empty: {pcm:?}");
    assert!(pcm.starts >= 2, "started again after the underrun: {pcm:?}");
}

#[test]
fn audio_that_comes_late_runs_the_pcm_dry_and_it_starts_again_only_with_data() {
    let mut t = Test::with_audio(24 * 4, 24, |c| FakeAudio {
        late: Some((600_000, Duration::from_millis(2500))),
        ..FakeAudio::ac3(c)
    });
    t.started("film.mkv");
    t.ended(Duration::from_secs(15));
    let st = t.p.status();
    assert_eq!(
        st.audio.map(|a| a.passthrough),
        Some(true),
        "the audio went on"
    );
    assert!(st.counters.audio_underruns >= 1, "{:?}", st.counters);
    let pcm = t.audio().pcm();
    assert!(pcm.underruns >= 1, "{pcm:?}");
    assert_eq!(pcm.empty_starts, 0, "never started empty: {pcm:?}");
    assert!(
        pcm.starts >= 2,
        "started again when the audio came: {pcm:?}"
    );
}

#[test]
fn a_short_gap_in_the_audio_is_filled_with_silence() {
    let mut t = Test::with_audio(24 * 4, 24, |c| FakeAudio {
        gap_us: Some((1_000_000, 2_500_000)),
        ..FakeAudio::ac3(c)
    });
    t.started("film.mkv");
    t.ended(Duration::from_secs(15));
    let st = t.p.status();
    assert!(st.counters.dropped < 12, "{:?}", st.counters);
    let pcm = t.audio().pcm();
    // from the end of the packet before the gap (992 + 32 ms) to the next one (2528 ms)
    assert!(
        pcm.lead_ins.contains(&((2_528 - 1_024) * 48)),
        "silence for the gap: {:?}",
        pcm.lead_ins
    );
    assert_eq!(st.counters.audio_underruns, 0, "{:?}", st.counters);
    assert_eq!(pcm.starts, 1, "{pcm:?}");
}

#[test]
fn a_long_gap_in_the_audio_lets_the_video_run_on_and_the_audio_rejoin() {
    let mut t = Test::with_audio(24 * 6, 24, |c| FakeAudio {
        gap_us: Some((800_000, 3_900_000)),
        ..FakeAudio::ac3(c)
    });
    t.started("film.mkv");
    let jump = clock_jump_until_the_end(&t.p, Duration::from_secs(20));
    t.ended(Duration::from_secs(5));
    assert!(
        jump < Duration::from_millis(80),
        "the clock jumped {jump:?}"
    );
    let st = t.p.status();
    assert_eq!(
        st.audio.map(|a| a.passthrough),
        Some(true),
        "the audio went on"
    );
    assert!(st.counters.dropped < 12, "{:?}", st.counters);
    let pcm = t.audio().pcm();
    assert!(pcm.starts >= 2 && pcm.resets >= 1, "{pcm:?}");
    assert_eq!(pcm.empty_starts, 0, "{pcm:?}");
}

#[test]
fn pausing_without_a_hardware_pause_drops_and_refills() {
    let mut t = Test::with_audio(72, 24, |c| FakeAudio {
        can_pause: false,
        ..FakeAudio::ac3(c)
    });
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(400)));
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    std::thread::sleep(Duration::from_millis(300));
    let a = t.p.status().position;
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(t.p.status().position, a, "paused");
    t.p.play();
    t.ended(Duration::from_secs(15));
    let pcm = t.audio().pcm();
    assert_eq!((pcm.hw_pauses, pcm.empty_starts), (0, 0), "{pcm:?}");
    assert!(
        pcm.resets >= 1 && pcm.starts >= 2,
        "dropped and started again: {pcm:?}"
    );
}

#[test]
fn audio_that_doesnt_come_lets_the_video_run_on_the_system_clock() {
    // the audio's first packet is a minute in: the demuxer doesn't reach it for a while
    let mut t = Test::with_audio(24 * 90, 24, |c| FakeAudio {
        start_us: 60_000_000,
        ..FakeAudio::ac3(c)
    });
    t.started("film.mkv");
    assert!(
        wait_for(&t.p, |s| s.position > Duration::from_millis(500)),
        "the clock runs: {:?}",
        t.p.status().position
    );
    t.p.stop();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Idle));
    assert_eq!(t.audio().pcm().starts, 0);
}

#[test]
fn audio_that_starts_late_joins_the_running_clock() {
    let mut t = Test::with_audio(24 * 5, 24, |c| FakeAudio {
        start_us: 3_500_000,
        ..FakeAudio::ac3(c)
    });
    t.started("film.mkv");
    let jump = clock_jump_until_the_end(&t.p, Duration::from_secs(20));
    t.ended(Duration::from_secs(5));
    assert!(
        jump < Duration::from_millis(80),
        "the clock jumped {jump:?}"
    );
    let st = t.p.status();
    // nothing skipped at the start for a long lead-in
    assert!(st.counters.dropped < 12, "{:?}", st.counters);
    let pcm = t.audio().pcm();
    assert!(pcm.starts >= 1, "{pcm:?}");
    // the joining audio: its lead-in, then its first burst
    let lead = pcm.lead_ins.first().copied().unwrap_or(0);
    assert!(lead > 0 && lead <= 2 * 48000, "lead-in {lead} frames");
    assert_eq!(
        pcm.stream[..2],
        [Chunk::Silence(lead), Chunk::Packet(3_500_000)],
        "{:?}",
        &pcm.stream[..3]
    );
}

/// The start and a seek's start drop nothing: the PCM starts when its clock puts the frames
/// on the vblanks, and the presenter sees that clock before it runs (on the Pi every start
/// dropped a frame 16 frames in). A commit the busy test machine made late may cost a frame
/// on its own; only then is a drop allowed.
#[test]
fn a_start_and_a_seek_drop_no_frame() {
    let mut t = Test::with_audio(24 * 6, 24, FakeAudio::ac3);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(1500)));
    t.p.seek(3.0, false);
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
        && s.position >= Duration::from_millis(4500)));
    let c = t.p.status().counters;
    assert!((c.dropped == 0 && c.repeated == 0) || c.late > 0, "{c:?}");
}

#[test]
fn the_lead_in_goes_out_before_the_first_burst() {
    // AC3 20 ms after the video: 960 zero frames, then the first burst
    let mut t = Test::with_audio(48, 24, |c| FakeAudio {
        start_us: 20_000,
        ..FakeAudio::ac3(c)
    });
    t.started("film.mkv");
    let end = Instant::now() + Duration::from_secs(5);
    while t.audio().pcm().starts == 0 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    t.p.stop();
    let pcm = t.audio().pcm();
    assert_eq!(
        pcm.stream[..2],
        [Chunk::Silence(960), Chunk::Packet(20_000)],
        "{:?}",
        &pcm.stream[..4]
    );
}

#[test]
fn truehd_starts_at_its_first_packet_that_packs() {
    // the packer refuses packets before the first major sync; the audio's timeline starts
    // at the first one it takes, with silence before it back to the video's start
    let mut t = Test::with_audio_on_pause_bursts(48, 24, |c| FakeAudio {
        refuse_first: 30,
        ..FakeAudio::truehd(c)
    });
    t.started("film.mkv");
    let end = Instant::now() + Duration::from_secs(5);
    while t.audio().pcm().starts == 0 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    t.p.stop();
    let pcm = t.audio().pcm();
    assert_eq!(
        pcm.packed.first(),
        Some(&(30 * 833)),
        "{:?}",
        &pcm.packed[..3]
    );
    // in whole runs of 64 frames on HBR (the rewind rule): at most 0.33 ms more
    let want = (30 * 833 * 192_000 / 1_000_000u64).div_ceil(64) * 64;
    assert_eq!(pcm.lead_ins.first(), Some(&want));
}

#[test]
fn a_busy_display_keeps_the_frame_for_the_next_refresh() {
    let mut t = Test::new(48, false, |_, _| {});
    // set before the start: on the virtual clock the whole file can be up before this
    // thread runs again. The modeset blocks, so the first non-blocking commits are frames'.
    t.fake.lock().unwrap().busy_commits = 5;
    t.started("film.mkv");
    t.ended(Duration::from_secs(20));
    let st = t.p.status();
    assert!(st.counters.late >= 1, "{:?}", st.counters);
    assert_eq!(
        st.counters.shown + st.counters.dropped,
        47,
        "{:?}",
        st.counters
    );
}

#[test]
fn a_damaged_packet_is_skipped_and_counted() {
    let mut t = Test::new(48, false, |b, _| b.bad_frames = vec![10, 11, 12]);
    t.started("film.mkv");
    t.ended(Duration::from_secs(20));
    let st = t.p.status();
    assert_eq!(st.counters.decode_errors, 3, "{:?}", st.counters);
    assert_eq!(
        st.counters.shown + st.counters.dropped,
        44,
        "{:?}",
        st.counters
    );
}

#[test]
fn a_decoder_error_at_the_end_still_ends_the_file() {
    let mut t = Test::new(48, false, |b, _| b.bad_end = true);
    t.started("film.mkv");
    t.ended(Duration::from_secs(20));
    let st = t.p.status();
    assert_eq!(st.state, PlayerState::Ended);
    assert_eq!(st.counters.decode_errors, 1, "{:?}", st.counters);
    back_in_the_ui_mode(&t.display);
}

#[test]
fn a_run_of_damaged_packets_fails_the_file() {
    let mut t = Test::new(96, false, |b, _| b.bad_frames = (5..60).collect());
    t.p.open(Path::new("film.mkv"));
    let ev = events_until(&t.rx, &PlayerEvent::Ended, Duration::from_secs(20));
    assert!(
        matches!(ev.last(), Some(PlayerEvent::Failed(m)) if m.text.contains("in a row")),
        "{ev:?}"
    );
    back_in_the_ui_mode(&t.display);
}

// --- software video ---

/// A software stream through scanout buffers: the overlay names the decoder, seeks flush it
/// (no new decoder, the same buffers), each buffer is imported once, and when the file ends
/// every buffer is back and freed.
#[test]
fn a_software_stream_uses_a_small_pool_through_seeks_and_frees_it_at_the_end() {
    let mut t = Test::new(24 * 600, false, |b, _| {
        b.codec = "h264";
        b.gop = 12;
    });
    t.started("film.mkv");
    let st = t.p.status();
    let v = st.video.expect("video info");
    assert_eq!(v.codec, "h264");
    assert!(!v.hardware);
    assert_eq!(v.decoder, "software fake, 4 threads");
    for to in [120.0, 300.0, 590.0] {
        t.p.seek(to, false);
        assert!(
            wait_for(&t.p, |s| s.position >= Duration::from_secs(to as u64)),
            "position after the seek to {to}: {:?}",
            t.p.status().position
        );
    }
    t.ended(Duration::from_secs(30));
    assert_eq!(
        t.backend.decoders.load(Ordering::Relaxed),
        1,
        "a software decoder is flushed on a seek, not opened anew"
    );
    let alloc = &t.backend.scanout;
    let made = alloc.allocated.load(Ordering::Relaxed);
    let capacity = settings().frame_queue as u64 + 4;
    assert!(
        (2..=capacity).contains(&made),
        "{made} buffers made, at most {capacity}"
    );
    // one framebuffer per buffer, not per frame
    let imports = t.fake.lock().unwrap().imports;
    assert!(imports <= made, "{imports} imports for {made} buffers");
    // every write bracketed for the display's caches
    assert_eq!(
        alloc.begins.load(Ordering::Relaxed),
        alloc.ends.load(Ordering::Relaxed)
    );
    // the file is over: no buffer is held any more
    assert!(
        wait_until(|| alloc.live.load(Ordering::Relaxed) == 0),
        "{} buffers still alive",
        alloc.live.load(Ordering::Relaxed)
    );
    back_in_the_ui_mode(&t.display);
}

fn wait_until(what: impl Fn() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end {
        if what() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    false
}

/// HEVC the Pi's block can't decode (4:2:2, 12-bit): get_format falls back to software in
/// the same decoder; the overlay says so from the first frame.
#[test]
fn hevc_the_hardware_refuses_falls_back_to_software() {
    let mut t = Test::new(48, false, |b, _| b.hw_refuses = true);
    t.started("422.mkv");
    let v = t.p.status().video.expect("video info");
    assert!(!v.hardware, "{v:?}");
    assert!(v.decoder.starts_with("software"), "{v:?}");
    t.ended(Duration::from_secs(20));
    let st = t.p.status();
    assert_eq!(
        st.counters.shown + st.counters.dropped,
        47,
        "{:?}",
        st.counters
    );
    assert!(t.backend.scanout.allocated.load(Ordering::Relaxed) > 0);
}

/// A CPU too slow for the stream: frames decoded behind the clock are dropped (counted)
/// rather than queued, the decoder skips work, and the video keeps up with the clock
/// instead of drifting behind it.
#[test]
fn a_slow_software_decoder_drops_late_frames_instead_of_drifting() {
    // 60 ms a frame for a 41.7 ms period: 44 % too slow without help
    let mut t = Test::new(24 * 4, true, |b, _| {
        b.codec = "h264";
        b.decode_cost = Duration::from_millis(60);
        b.gop = 48;
    });
    t.p.configure(&Settings {
        catch_up: true,
        ..settings()
    });
    let t0 = Instant::now();
    t.started("slow.mkv");
    t.ended(Duration::from_secs(30));
    let took = t0.elapsed();
    let st = t.p.status();
    assert!(
        st.counters.dropped_decoding > 0,
        "late frames are dropped: {:?}",
        st.counters
    );
    assert!(st.counters.dropped >= st.counters.dropped_decoding);
    let levels = t.backend.levels.lock().unwrap().clone();
    assert!(
        levels.contains(&CatchUp::LoopFilter) && levels.contains(&CatchUp::NonRef),
        "{levels:?}"
    );
    // a frame on screen is near the clock, not seconds behind it
    assert!(
        st.av_offset_micros.abs() < 250_000,
        "A/V offset {} µs",
        st.av_offset_micros
    );
    // 4 s of video; drifting it would take 5.8 s and more
    assert!(took < Duration::from_millis(5500), "took {took:?}");
}

/// A decoder too slow for the stream whose levers do nothing (libdav1d, vp9): frames stay
/// late for good, yet the picture keeps moving (a late frame let through every 250 ms or
/// so), not frozen on the last frame on time.
#[test]
fn a_slow_decoder_without_levers_still_moves_the_picture() {
    let mut t = Test::new(24 * 4, true, |b, _| {
        b.codec = "av1";
        b.decode_cost = Duration::from_millis(60);
        b.levers = false;
    });
    t.p.configure(&Settings {
        catch_up: true,
        ..settings()
    });
    t.started("slow-av1.mkv");
    let mut shown = Vec::new();
    let end = Instant::now() + Duration::from_secs(30);
    while Instant::now() < end {
        let st = t.p.status();
        if st.state == PlayerState::Ended {
            break;
        }
        shown.push((Instant::now(), st.counters.shown));
        std::thread::sleep(Duration::from_millis(20));
    }
    t.ended(Duration::from_secs(30));
    let st = t.p.status();
    assert!(st.counters.dropped_decoding > 0, "{:?}", st.counters);
    // frozen, about 3 frames would show (those before the decoder fell a period behind)
    assert!(st.counters.shown >= 10, "{:?}", st.counters);
    // and the longest stretch without a new frame stays well under a second
    let mut longest = Duration::ZERO;
    let mut since = None;
    let mut last = 0;
    for (at, n) in shown {
        if n != last || since.is_none() {
            since = Some(at);
            last = n;
        } else if let Some(s) = since {
            longest = longest.max(at - s);
        }
    }
    assert!(
        longest < Duration::from_millis(700),
        "stood still {longest:?}"
    );
}

/// The same CPU with catch-up off (TERN_CATCH_UP=0): every frame is shown, late.
#[test]
fn without_catch_up_a_slow_decoder_shows_every_frame_late() {
    let mut t = Test::new(24, true, |b, _| {
        b.codec = "h264";
        b.decode_cost = Duration::from_millis(60);
    });
    t.p.configure(&Settings {
        catch_up: false,
        ..settings()
    });
    t.started("slow.mkv");
    t.ended(Duration::from_secs(30));
    let st = t.p.status();
    assert_eq!(st.counters.dropped_decoding, 0, "{:?}", st.counters);
    assert!(t.backend.levels.lock().unwrap().is_empty());
}

/// 1080i25 decoded in software: bwdif gives a frame per field, so the mode is 1080p50 (not
/// 25); with deinterlacing off the frames are shown woven at 1080p25.
#[test]
fn interlaced_software_video_plays_at_field_rate() {
    let ui = vec![
        mode(1920, 1080, 148500, 2200, 1125, true),
        mode(1920, 1080, 148500, 2640, 1125, false),
        mode(1920, 1080, 74250, 2640, 1125, false),
    ];
    for (deinterlace, refresh, label) in [
        (true, 50_000, "software fake, 4 threads, bwdif"),
        (false, 25_000, "software fake, 4 threads"),
    ] {
        let s = Settings {
            deinterlace,
            ..settings()
        };
        let (dev, _fake) = FakeDevice::pi5(ui.clone(), 0, None);
        let display = Arc::new(
            Display::with_device(Box::new(dev), DisplayConfig::from_settings(&s))
                .expect("the fake display opens"),
        );
        let mut b = FakeBackend::new(25 * 4, FrameRate::new(25, 1));
        b.codec = "mpeg2video";
        b.interlaced = true;
        let (tx, rx) = mpsc::channel();
        let mut p = Player::new(Arc::new(b), display.clone(), s, tx).expect("the player starts");
        p.open(Path::new("concert.ts"));
        let started = events_until(&rx, &PlayerEvent::Started, Duration::from_secs(10));
        assert!(started.contains(&PlayerEvent::Started), "{started:?}");
        let st = p.status();
        let d = st.display.expect("the display as set");
        assert_eq!(d.refresh_millihertz, refresh, "deinterlace {deinterlace}");
        assert_eq!(d.mode_match, "exact");
        assert_eq!(st.video.expect("video").decoder, label);
        let ev = events_until(&rx, &PlayerEvent::Ended, Duration::from_secs(20));
        assert_eq!(ev.last(), Some(&PlayerEvent::Ended), "{ev:?}");
        let c = p.status().counters;
        // a frame per field: twice the frames, every one shown or dropped
        let frames = if deinterlace { 200 } else { 100 };
        assert_eq!(c.shown + c.dropped, frames - 1, "{c:?}");
        assert_eq!(display.output().mode, ui[0], "the UI mode again");
    }
}

// --- subtitles ---

use crate::fake::{FakeCue, FakeSubs};
use tern_core::subtitle::{SubtitleMode, SubtitleStream};
use tern_display::fake::{OVERLAY2, PRIMARY, prop};

const F: i64 = 41_708; // a frame at 24000/1001, the fake's pts step

fn pgs(lang: &str, cues: Vec<FakeCue>) -> FakeSubs {
    FakeSubs {
        stream: SubtitleStream {
            name: "hdmv_pgs_subtitle".into(),
            decodable: true,
            language: lang.into(),
            ..SubtitleStream::default()
        },
        cues,
    }
}

fn cue(start: i64, end: Option<i64>, width: u32, forced: bool) -> FakeCue {
    FakeCue {
        start_us: start,
        end_us: end,
        width,
        forced,
        ..FakeCue::default()
    }
}

/// What the subtitle plane showed (the picture's width, 0 for off) from which frame on, in
/// the order of the commits: frames counted by the commits that carry one.
fn plane_changes(fake: &Arc<Mutex<FakeState>>) -> Vec<(i64, u32)> {
    plane_walk(fake).0
}

/// A log for [`FakeBackend::frames_up`].
fn up_log() -> Arc<Mutex<Vec<i64>>> {
    Arc::new(Mutex::new(Vec::new()))
}

/// The frames that went up (by number), in order: on a loaded machine the presenter drops
/// frames now and then (on the fake's virtual clock whenever the decoder thread is slower
/// than the presenter in real time), so the n-th commit with a frame is not frame n.
fn frames_up(log: &Mutex<Vec<i64>>) -> Vec<i64> {
    let mut up: Vec<i64> = log.lock().unwrap().iter().map(|pts| pts / F).collect();
    up.sort_unstable();
    up.dedup();
    up
}

/// [`plane_changes`] by the frame each commit carried, from the fake decoder's log.
fn plane_changes_by_frame(fake: &Arc<Mutex<FakeState>>, up: &[i64]) -> Vec<(i64, u32)> {
    let (changes, frames) = plane_walk(fake);
    assert_eq!(frames, up.len(), "a frame commit for each frame up: {up:?}");
    changes
        .into_iter()
        .map(|(n, w)| (usize::try_from(n).map_or(-1, |n| up[n]), w))
        .collect()
}

/// The changes `want` lists (at the frames where cues start and end) as the frames that went
/// up show them: each with the first frame up from its own on. With no frame dropped that is
/// `want` itself; a frame dropped only moves a change to the next frame up.
fn expected_on(want: &[(i64, u32)], up: &[i64]) -> Vec<(i64, u32)> {
    let mut out: Vec<(i64, u32)> = Vec::new();
    for &(frame, width) in want {
        let Some(&at) = up.iter().find(|&&f| f >= frame) else {
            continue;
        };
        // changes that land on one frame: the last one shows
        if out.last().is_some_and(|l| l.0 == at) {
            out.pop();
        }
        if out.last().is_none_or(|l| l.1 != width) {
            out.push((at, width));
        }
    }
    out
}

/// [`plane_changes`], and how many commits carried a frame.
fn plane_walk(fake: &Arc<Mutex<FakeState>>) -> (Vec<(i64, u32)>, usize) {
    let s = fake.lock().unwrap();
    let (mut frame, mut out) = (-1i64, Vec::new());
    for (c, flags) in &s.commits {
        // refused, or the modeset's test
        if flags & 0x8000_0000 != 0 || flags & tern_display::fake::TEST_ONLY != 0 {
            continue;
        }
        let get = |o: u32, p: u32| c.iter().find(|t| t.0 == o && t.1 == p).map(|t| t.2);
        if get(PRIMARY, prop::PRIMARY_BASE + prop::FB_ID).is_some_and(|f| f > 0) {
            frame += 1;
        }
        let base = prop::OVERLAY2_BASE;
        if let Some(fb) = get(OVERLAY2, base + prop::FB_ID) {
            let w = if fb == 0 {
                0
            } else {
                get(OVERLAY2, base + prop::SRC_W).map_or(0, |v| (v >> 16) as u32)
            };
            if out.last().is_none_or(|l: &(i64, u32)| l.1 != w) {
                out.push((frame, w));
            }
        }
    }
    (out, usize::try_from(frame + 1).unwrap_or(0))
}

fn with_subs(t: &mut Test, mode: SubtitleMode) {
    t.p.configure(&Settings {
        subtitle_mode: mode,
        ..settings()
    });
}

#[test]
fn forced_only_shows_the_forced_pictures_on_their_frames() {
    let log = up_log();
    let l = log.clone();
    let mut t = Test::new(80, false, move |b, _| {
        b.frames_up = Some(l);
        b.subtitles = vec![pgs(
            "eng",
            vec![
                cue(10 * F, Some(20 * F), 200, true),
                cue(30 * F, Some(40 * F), 300, false),
                // no end: until the clearing display set at frame 60
                cue(50 * F, None, 400, true),
                FakeCue {
                    start_us: 60 * F,
                    clear: true,
                    ..FakeCue::default()
                },
            ],
        )];
    });
    with_subs(&mut t, SubtitleMode::ForcedOnly);
    t.started("forced.mkv");
    assert_eq!(
        t.p.status().subtitles,
        "Forced only: #2 eng PGS",
        "the PGS's forced pictures (no audio language: any)"
    );
    t.ended(Duration::from_secs(20));
    let up = frames_up(&log);
    assert_eq!(
        plane_changes_by_frame(&t.fake, &up),
        expected_on(&[(0, 0), (10, 200), (20, 0), (50, 400), (60, 0)], &up),
        "each change in the commit of the frame at the cue's start or end"
    );
}

#[test]
fn a_full_track_shows_each_picture_until_the_next() {
    let log = up_log();
    let l = log.clone();
    let mut t = Test::new(60, false, move |b, _| {
        b.frames_up = Some(l);
        b.subtitles = vec![
            pgs("ger", vec![cue(5 * F, Some(50 * F), 100, false)]),
            pgs(
                "eng",
                vec![
                    cue(10 * F, Some(30 * F), 200, false),
                    cue(20 * F, Some(25 * F), 300, false),
                ],
            ),
        ];
    });
    t.p.configure(&Settings {
        subtitle_mode: SubtitleMode::On,
        subtitle_languages: vec!["eng".into()],
        ..settings()
    });
    t.started("full.mkv");
    assert_eq!(t.p.status().subtitles, "#3 eng PGS");
    t.ended(Duration::from_secs(20));
    // a picture event is the screen's whole subtitles: the first doesn't come back when
    // the second ends before it
    let up = frames_up(&log);
    assert_eq!(
        plane_changes_by_frame(&t.fake, &up),
        expected_on(&[(0, 0), (10, 200), (20, 300), (25, 0)], &up)
    );
}

#[test]
fn a_refused_subtitle_plane_keeps_the_video_playing() {
    let mut t = Test::new(80, false, |b, _| {
        b.subtitles = vec![pgs(
            "eng",
            (0..7)
                .map(|i| cue((5 + 10 * i) * F, Some((10 + 10 * i) * F), 200, false))
                .collect(),
        )];
    });
    // the kernel takes no picture on the subtitle plane
    t.fake.lock().unwrap().refuse_plane = Some((OVERLAY2, libc::ENOMEM));
    with_subs(&mut t, SubtitleMode::On);
    t.started("refused.mkv");
    t.ended(Duration::from_secs(20));
    let changes = plane_changes(&t.fake);
    assert!(changes.iter().all(|&(_, w)| w == 0), "{changes:?}");
    // each refused frame commit went again at once, with the same frame and no picture
    let s = t.fake.lock().unwrap();
    let get = |c: &[(u32, u32, u64)], o: u32, p: u32| {
        c.iter().find(|x| x.0 == o && x.1 == p).map(|x| x.2)
    };
    let mut refused = 0;
    for pair in s.commits.windows(2) {
        let ((c, flags), (next, next_flags)) = (&pair[0], &pair[1]);
        let frame = get(c, PRIMARY, prop::PRIMARY_BASE + prop::FB_ID);
        if flags & 0x8000_0000 == 0 || frame.is_none() {
            continue;
        }
        refused += 1;
        assert_eq!(next_flags & 0x8000_0000, 0, "the retry went through");
        assert_eq!(get(next, PRIMARY, prop::PRIMARY_BASE + prop::FB_ID), frame);
        assert_eq!(
            get(next, OVERLAY2, prop::OVERLAY2_BASE + prop::FB_ID),
            Some(0)
        );
    }
    assert!(refused >= 4, "the pictures were tried: {refused}");
}

#[test]
fn pictures_past_the_size_or_the_budget_clear_instead() {
    use crate::backend::PacketMeta;
    use crate::fake::{FakePacket, FakeSubDecoder};
    use crate::subs::{Cues, Stage};
    let (dev, _fake) = FakeDevice::pi5(modes(), 0, None);
    let display = Display::with_device(Box::new(dev), DisplayConfig::from_settings(&settings()))
        .expect("the fake display opens");
    // room for two 200x10 pictures (8000 bytes each)
    let cues = Cues::with_budget(16_000);
    let mut stage = Stage::new(
        2,
        false,
        FakeSubDecoder,
        Dynamic::Sdr,
        (1920, 1080),
        None,
        cues.epoch(),
    );
    let meta = |c: &FakeCue| PacketMeta {
        stream: 2,
        pts_us: Some(c.start_us),
        duration_us: 0,
        key: true,
        size: 1,
    };
    for c in [
        cue(1_000_000, None, 200, false),
        cue(2_000_000, None, 200, false),
        cue(3_000_000, None, 200, false),
    ] {
        stage.packet(meta(&c), FakePacket::subtitle(c), &display, &cues, true);
    }
    assert_eq!((stage.pictures, stage.dropped), (2, 1));
    assert_eq!(cues.bytes(), 16_000);
    assert!(cues.for_frame(1_500_000, 0).is_some());
    // the third: over the budget, a clear
    assert!(cues.for_frame(3_500_000, 0).is_none());
    // the first two shown and gone: room again
    let c = cue(4_000_000, None, 300, false);
    stage.packet(meta(&c), FakePacket::subtitle(c), &display, &cues, true);
    let (_, buf) = cues.for_frame(4_500_000, 0).expect("made");
    assert_eq!(buf.width(), 300);
    // a picture made for an epoch before the list was emptied is not taken
    let old = cues.epoch();
    cues.clear();
    let c = cue(5_000_000, None, 300, false);
    stage.packet(meta(&c), FakePacket::subtitle(c), &display, &cues, true);
    assert!(cues.is_empty());
    stage.flush(old + 1, 1, 5_000_000);
    stage.packet(meta(&c), FakePacket::subtitle(c), &display, &cues, true);
    assert_eq!(cues.len(), 1);
}

/// A frame from before a seek (the presenter in a step begun before it) neither prunes the
/// new position's cues nor shows one of them: the list is the new generation's.
#[test]
fn a_frame_from_before_a_seek_leaves_the_new_cues() {
    use crate::backend::PacketMeta;
    use crate::fake::{FakePacket, FakeSubDecoder};
    use crate::subs::{Cues, Stage};
    let (dev, _fake) = FakeDevice::pi5(modes(), 0, None);
    let display = Display::with_device(Box::new(dev), DisplayConfig::from_settings(&settings()))
        .expect("the fake display opens");
    let cues = Cues::default();
    // generation 0 played at 600 s; the seek back to 100 s is generation 1
    let epoch = cues.seek(1);
    let mut stage = Stage::new(
        2,
        false,
        FakeSubDecoder,
        Dynamic::Sdr,
        (1920, 1080),
        None,
        epoch,
    );
    let c = cue(100_000_000, Some(105_000_000), 200, false);
    let meta = PacketMeta {
        stream: 2,
        pts_us: Some(c.start_us),
        duration_us: 0,
        key: true,
        size: 1,
    };
    stage.packet(meta, FakePacket::subtitle(c), &display, &cues, true);
    assert!(cues.for_frame(600_000_000, 0).is_none());
    assert_eq!(
        cues.for_frame(100_500_000, 1).map(|(_, b)| b.width()),
        Some(200),
        "the cue at 100 s is still there"
    );
}

fn shown_width(d: &Display) -> Option<u32> {
    d.subtitle_shown().map(|b| b.width())
}

fn wait_shown(d: &Display, want: Option<u32>) -> bool {
    // a switch of track shows from the demuxer's read position on: up to its 96 packets
    // (4 s) after the frame on screen
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if shown_width(d) == want {
            return true;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    false
}

#[test]
fn pause_keeps_the_picture_seek_and_stop_clear_it() {
    let s = 1_000_000;
    let mut t = Test::new(24 * 60, true, |b, _| {
        b.subtitles = vec![pgs(
            "eng",
            vec![
                cue(s / 2, Some(30 * s), 200, false),
                cue(11 * s, Some(40 * s), 400, false),
            ],
        )];
    });
    with_subs(&mut t, SubtitleMode::On);
    t.started("seek.mkv");
    assert!(wait_shown(&t.display, Some(200)), "the first cue");
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(shown_width(&t.display), Some(200), "paused: it stays");
    t.p.play();
    // a seek past the first cue's start: the list is emptied, that cue is not read again
    t.p.seek(10.0, false);
    assert!(wait_shown(&t.display, None), "cleared by the seek");
    assert!(
        wait_shown(&t.display, Some(400)),
        "the next cue after the target"
    );
    t.p.stop();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Idle));
    assert_eq!(shown_width(&t.display), None, "stop takes the plane off");
    let changes = plane_changes(&t.fake);
    assert_eq!(changes.last().map(|c| c.1), Some(0), "{changes:?}");
}

#[test]
fn the_subtitle_key_steps_through_off_forced_and_each_track() {
    let s = 1_000_000;
    let mut t = Test::new(24 * 60, true, |b, _| {
        // a cue a second on each track
        let every = |width, forced| {
            (1..55)
                .map(|k| cue(k * s, Some(k * s + s * 9 / 10), width, forced))
                .collect()
        };
        b.subtitles = vec![pgs("eng", every(200, false)), pgs("ger", every(300, true))];
    });
    with_subs(&mut t, SubtitleMode::Off);
    t.started("keys.mkv");
    assert_eq!(t.p.status().subtitles, "Off");
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(shown_width(&t.display), None, "off: nothing read");
    // forced only: the English PGS's forced pictures (it has none); then each track, whose
    // cues show from the demuxer's read position on (a few seconds ahead), then off
    let steps = [
        ("Forced only: #2 eng PGS", None),
        ("#2 eng PGS", Some(200)),
        ("#3 ger PGS", Some(300)),
        ("Off", None),
    ];
    for (label, shown) in steps {
        t.p.cycle_subtitles();
        assert!(wait_for(&t.p, |s| s.subtitles == label), "{label}");
        assert!(wait_shown(&t.display, shown), "{label}");
    }
    t.p.stop();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Idle));
}

// --- text subtitles, files beside the media, switching tracks ---

fn text_track(lang: &str, name: &str, cues: Vec<FakeCue>) -> FakeSubs {
    FakeSubs {
        stream: SubtitleStream {
            name: name.into(),
            decodable: true,
            language: lang.into(),
            ..SubtitleStream::default()
        },
        cues,
    }
}

fn text_cue(start: i64, end: i64, letters: u32) -> FakeCue {
    FakeCue {
        start_us: start,
        end_us: Some(end),
        width: letters,
        text: true,
        ..FakeCue::default()
    }
}

fn text_log() -> Arc<Mutex<crate::fake::FakeTextLog>> {
    Arc::new(Mutex::new(crate::fake::FakeTextLog::default()))
}

#[test]
fn text_subtitles_are_rendered_ahead_and_shown_on_their_frames() {
    let log = text_log();
    let l = log.clone();
    let up_log = up_log();
    let u = up_log.clone();
    let mut t = Test::new(100, true, move |b, _| {
        b.text = Some(l);
        b.frames_up = Some(u);
        b.fonts = vec![tern_core::subtitle::FontFile {
            name: "a.ttf".into(),
            data: vec![0u8, 1, 0, 0].into(),
        }];
        b.subtitles = vec![
            pgs("eng", vec![cue(5 * F, Some(90 * F), 500, false)]),
            text_track(
                "eng",
                "subrip",
                vec![
                    text_cue(10 * F, 30 * F, 5),
                    // overlapping: both bars side by side
                    text_cue(20 * F, 40 * F, 3),
                    text_cue(60 * F, 70 * F, 12),
                ],
            ),
        ];
    });
    t.p.configure(&Settings {
        subtitle_mode: SubtitleMode::On,
        subtitle_languages: vec!["eng".into()],
        ..settings()
    });
    t.started("text.mkv");
    assert_eq!(
        t.p.status().subtitles,
        "#3 eng SRT",
        "with a renderer, text comes before pictures"
    );
    t.ended(Duration::from_secs(20));
    let up = frames_up(&up_log);
    assert_eq!(
        plane_changes_by_frame(&t.fake, &up),
        expected_on(
            &[
                (0, 0),
                (10, 50),
                (20, 80),
                (30, 30),
                (40, 0),
                (60, 120),
                (70, 0)
            ],
            &up
        ),
        "each change in the commit of its frame"
    );
    let l = log.lock().unwrap();
    // SRT gets Tern's style, not the file's fonts
    assert_eq!(l.tracks, [(false, 0, "[Script Info]".to_string())]);
    assert_eq!(l.added, 3);
    assert_eq!(l.layouts.last().map(|x| x.screen), Some((1920, 1080)));
    // a render at each start and end, not every frame
    assert!(l.renders.len() < 20, "{:?}", l.renders);
}

#[test]
fn moving_text_renders_each_frame_and_a_slow_renderer_skips_ahead() {
    for (cost, slow) in [(Duration::ZERO, false), (Duration::from_millis(90), true)] {
        let log = text_log();
        let l = log.clone();
        let mut t = Test::new(120, true, move |b, _| {
            b.text = Some(l);
            b.text_cost = cost;
            b.subtitles = vec![text_track(
                "eng",
                "ass",
                vec![FakeCue {
                    moving: true,
                    ..text_cue(10 * F, 100 * F, 4)
                }],
            )];
        });
        t.p.configure(&Settings {
            subtitle_mode: SubtitleMode::On,
            ..settings()
        });
        t.started("karaoke.mkv");
        t.ended(Duration::from_secs(20));
        let l = log.lock().unwrap();
        // an ASS stream keeps its header (the fake's is "[Script Info]")
        assert_eq!(l.tracks.len(), 1);
        assert!(l.tracks[0].0, "styled");
        let within: Vec<i64> = l
            .renders
            .iter()
            .copied()
            .filter(|&r| (10 * F..100 * F).contains(&r))
            .collect();
        if slow {
            // 90 ms a render against 42 ms frames: about every other frame, never behind
            assert!(
                within.len() < 60 && within.len() > 15,
                "{} renders",
                within.len()
            );
        } else {
            // every frame (the renderer's 40 ms steps change the picture each time)
            assert!(within.len() >= 85, "{} renders", within.len());
        }
        // the bar showed from its frame to its end either way, and the video kept time
        let changes = plane_changes(&t.fake);
        assert!(changes.iter().any(|c| c.1 == 40), "{changes:?}");
        assert_eq!(changes.last().map(|c| c.1), Some(0), "{changes:?}");
        let st = t.p.status();
        assert!(st.counters.dropped < 5, "{:?}", st.counters);
    }
}

/// A folder for a test's files, removed at the end.
struct Folder(std::path::PathBuf);

impl Folder {
    fn new(tag: &str) -> Folder {
        let p = std::env::temp_dir().join(format!("tern-media-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).expect("a temp folder");
        Folder(p)
    }

    fn put(&self, name: &str, bytes: &[u8]) {
        std::fs::write(self.0.join(name), bytes).expect("a test file");
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn an_srt_beside_the_media_is_found_read_and_seeks_exactly() {
    let dir = Folder::new("ext-srt");
    dir.put("film.mkv", b"");
    // Windows-1252 (an e with an acute accent), as old SRTs are; a forced file and one for
    // another film beside it
    let srt = b"1\r\n00:00:01,000 --> 00:00:03,000\r\nCaf\xe9\r\n\r\n2\r\n00:00:20,000 --> 00:00:40,000\r\nA long one\r\n\r\n";
    dir.put("film.en.srt", srt);
    dir.put(
        "film.en.forced.srt",
        b"1\n00:00:05,000 --> 00:00:06,000\nSign\n",
    );
    dir.put("other.en.srt", srt);
    let log = text_log();
    let l = log.clone();
    let mut t = Test::new(24 * 60, true, move |b, _| {
        b.text = Some(l);
        b.subtitles = vec![pgs("eng", vec![cue(F, Some(2 * F), 500, false)])];
    });
    t.p.configure(&Settings {
        subtitle_mode: SubtitleMode::On,
        subtitle_languages: vec!["eng".into()],
        ..settings()
    });
    t.p.open(&dir.0.join("film.mkv"));
    let ev = events_until(&t.rx, &PlayerEvent::Started, Duration::from_secs(10));
    assert!(ev.contains(&PlayerEvent::Started), "{ev:?}");
    // the file's own PGS is #2; the files beside it come after, the forced one first by
    // name; the full English file is chosen over the PGS (text, and put there to be used)
    assert_eq!(t.p.status().subtitles, "#4 eng SRT external");
    assert!(wait_shown(&t.display, Some(40)), "\"Café\", 4 letters");
    // a seek into the middle of the long cue shows it at once: the whole file is in memory
    t.p.seek(30.0, false);
    assert!(wait_shown(&t.display, Some(100)), "\"A long one\"");
    t.p.stop();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Idle));
    let l = log.lock().unwrap();
    assert_eq!(l.tracks, [(false, 0, "[Script Info]".to_string())]);
    assert_eq!(l.added, 2, "read once, kept through the seek");
    // nothing was written beside the media
    let mut names: Vec<String> = std::fs::read_dir(&dir.0)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "film.en.forced.srt",
            "film.en.srt",
            "film.mkv",
            "other.en.srt"
        ]
    );
}

/// A picture of a VobSub pair: its start in seconds, its size in bytes, forced.
type VobSubPicture = (u32, u16, bool);

/// A VobSub pair: for each language its code and its pictures, as `FakeBackend::open_vobsub`
/// shows them.
fn vobsub_pair(languages: &[(&str, &[VobSubPicture])]) -> (String, Vec<u8>) {
    let (mut idx, mut sub) = (String::from("size: 720x576\n"), Vec::new());
    for (n, (code, pictures)) in languages.iter().enumerate() {
        idx.push_str(&format!("id: {code}, index: {n}\n"));
        for (at, size, forced) in *pictures {
            let (m, s) = (at / 60, at % 60);
            let place = sub.len();
            idx.push_str(&format!(
                "timestamp: 00:{m:02}:{s:02}:000, filepos: {place:09x}\n"
            ));
            let mut data = vec![0u8; usize::from(*size)];
            data[..2].copy_from_slice(&size.to_be_bytes());
            data[usize::from(*size) - 1] = u8::from(*forced);
            // a pack, and in it one packet of the private stream
            sub.extend([0, 0, 1, 0xBA, 0x44, 0, 4, 0, 4, 1, 1, 0x89, 0xC3, 0xF8]);
            let len = (data.len() + 4) as u16;
            sub.extend([0, 0, 1, 0xBD]);
            sub.extend(len.to_be_bytes());
            sub.extend([0x81, 0, 0, 0x20 | n as u8]);
            sub.extend(data);
        }
    }
    (idx, sub)
}

/// A VobSub pair in the subtitle folder beside the film: a track for each language, its
/// pictures read along with the film, after a seek too, and only the forced ones when that is
/// what is asked for.
#[test]
fn a_vobsub_pair_in_a_subtitle_folder_is_read_along_with_the_film() {
    let dir = Folder::new("vobsub");
    dir.put("film.mkv", b"");
    let (idx, sub) = vobsub_pair(&[
        ("en", &[(0, 200, false), (3, 300, true), (20, 400, false)]),
        ("de", &[(0, 220, false), (2, 320, false), (21, 420, false)]),
    ]);
    std::fs::create_dir(dir.0.join("Subs")).expect("a folder");
    dir.put("Subs/Film.idx", idx.as_bytes());
    dir.put("Subs/Film.sub", &sub);
    let mut t = Test::new(24 * 60, true, |_, _| {});
    with_subs(&mut t, SubtitleMode::Off);
    t.p.open(&dir.0.join("film.mkv"));
    let ev = events_until(&t.rx, &PlayerEvent::Started, Duration::from_secs(10));
    assert!(ev.contains(&PlayerEvent::Started), "{ev:?}");
    let list = t.p.status().subtitle_list;
    let tracks: Vec<String> = list.iter().map(|s| s.describe()).collect();
    assert_eq!(tracks, ["#1 eng VobSub external", "#2 deu VobSub external"]);
    assert_eq!(shown_width(&t.display), None, "off until picked");
    t.p.select_subtitles(1);
    assert!(wait_shown(&t.display, Some(200)));
    assert!(wait_shown(&t.display, Some(300)));
    // a seek past the next one's start: it shows at once, being read from there
    t.p.seek(20.5, false);
    assert!(wait_shown(&t.display, Some(400)));
    t.p.select_subtitles(2);
    assert!(wait_shown(&t.display, Some(420)));
    // forced only, back at the start: not the first picture, the one marked forced
    t.p.stop();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Idle));
    with_subs(&mut t, SubtitleMode::ForcedOnly);
    t.p.open(&dir.0.join("film.mkv"));
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing));
    assert_eq!(
        t.p.status().subtitles,
        "Forced only: #1 eng VobSub external"
    );
    let end = Instant::now() + Duration::from_secs(10);
    let mut seen = None;
    while seen.is_none() && Instant::now() < end {
        seen = shown_width(&t.display);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(seen, Some(300), "the first picture isn't forced");
    t.p.stop();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Idle));
}

/// The folder under `dir` of the subtitles kept for `film` (`tern_core::kept`), made.
fn kept_folder(dir: &Folder, film: &std::path::Path) -> std::path::PathBuf {
    let stat = std::fs::metadata(film).expect("the film");
    let folder = tern_core::kept::film_folder(&dir.0, &stat);
    std::fs::create_dir_all(&folder).expect("the film's folder");
    folder
}

/// The answer to an `add_subtitle`, and the events before it.
fn added(t: &Test) -> (Option<Result<usize, TrackRefusal>>, Vec<PlayerEvent>) {
    let end = Instant::now() + Duration::from_secs(10);
    let mut before = Vec::new();
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match t.rx.recv_timeout(left) {
            Ok(PlayerEvent::SubtitleAdded(done)) => return (Some(done), before),
            Ok(e) => before.push(e),
            Err(_) => break,
        }
    }
    (None, before)
}

/// One line of an SRT of `letters` letters, from `from` to `to` (seconds).
fn srt(from: u32, to: u32, letters: usize) -> String {
    let at = |s: u32| format!("{:02}:{:02}:{:02},000", s / 3600, s / 60 % 60, s % 60);
    format!(
        "1\n{} --> {}\n{}\n\n",
        at(from),
        at(to),
        "x".repeat(letters)
    )
}

/// A subtitle got online while a film without subtitles plays: it shows at once where the
/// film is, with no seek (no decoder opened again, no frame late, the sound never short),
/// playing and paused; a second one, and the first one written anew, likewise.
#[test]
fn a_subtitle_got_online_joins_the_film_without_a_seek() {
    let (films, kept) = (Folder::new("add-film"), Folder::new("add-kept"));
    films.put("film.mkv", b"film");
    let film = films.0.join("film.mkv");
    let folder = kept_folder(&kept, &film);
    let (log, dir) = (text_log(), kept.0.clone());
    let l = log.clone();
    let mut t = Test::new(24 * 60, true, move |b, clock| {
        b.audio = Some(FakeAudio::ac3(clock));
        b.text = Some(l);
        b.kept = dir;
    });
    // no film: nothing to add to
    t.p.add_subtitle(&folder.join("1.eng.full.srt"));
    assert_eq!(added(&t).0, Some(Err(TrackRefusal::NoSuchTrack)));
    t.p.open(&film);
    let ev = events_until(&t.rx, &PlayerEvent::Started, Duration::from_secs(10));
    assert!(ev.contains(&PlayerEvent::Started), "{ev:?}");
    let st = t.p.status();
    assert!(st.subtitle_list.is_empty() && st.subtitles.is_empty());
    std::thread::sleep(Duration::from_millis(1500));
    let decoders = t.backend.decoders.load(Ordering::Relaxed);
    let before = t.p.status();

    // the cue began before the position: it shows from there on
    let one = folder.join("1.por-BR.full.Some.Film.WEB-GRP.srt");
    std::fs::write(&one, srt(0, 50, 5)).expect("written");
    let t0 = Instant::now();
    t.p.add_subtitle(&one);
    let (done, others) = added(&t);
    // the video is #0, the audio #1
    assert_eq!(done, Some(Ok(2)));
    assert_eq!(others, [], "no seek, nothing else");
    let st = t.p.status();
    let s = &st.subtitle_list[0];
    assert_eq!((s.index, s.external, s.online), (2, true, true));
    assert_eq!(
        (s.language.as_str(), s.title.as_str()),
        ("por-BR", "Some.Film.WEB-GRP")
    );
    assert_eq!(
        st.subtitle.map(|s| (s.selection, s.by_request, s.failed)),
        Some((Selection::Stream(2), true, None))
    );
    assert_eq!(st.subtitles, "#2 por-BR SRT online, \"Some.Film.WEB-GRP\"");
    assert!(wait_shown(&t.display, Some(50)));
    assert!(
        t0.elapsed() < Duration::from_millis(1000),
        "{:?}",
        t0.elapsed()
    );

    // paused: the next one shows too, and the film stays where it is
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    let two = folder.join("2.eng.forced.srt");
    std::fs::write(&two, srt(0, 50, 7)).expect("written");
    t.p.add_subtitle(&two);
    let (done, others) = added(&t);
    assert_eq!(done, Some(Ok(3)));
    assert_eq!(others, [PlayerEvent::Paused]);
    assert!(wait_shown(&t.display, Some(70)));
    let st = t.p.status();
    assert!(st.subtitle_list[1].forced && !st.subtitle_list[0].forced);

    // the one shown, its file written anew: read again, listed once
    std::fs::write(&two, srt(0, 50, 9)).expect("written");
    t.p.add_subtitle(&two);
    assert_eq!(added(&t).0, Some(Ok(3)));
    assert!(wait_shown(&t.display, Some(90)));
    assert_eq!(t.p.status().subtitle_list.len(), 2);
    // back to the first, as any track
    t.p.select_subtitles(2);
    assert!(wait_shown(&t.display, Some(50)));
    t.p.play();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(shown_width(&t.display), Some(50));

    let after = t.p.status();
    assert_eq!(
        t.backend.decoders.load(Ordering::Relaxed),
        decoders,
        "no seek"
    );
    assert_eq!(
        after.counters.audio_underruns, before.counters.audio_underruns,
        "the sound went on"
    );
    assert!(after.counters.dropped <= before.counters.dropped + 2);
    t.p.stop();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Idle));
}

/// What isn't a subtitle kept for this film, or holds nothing, is refused, and nothing
/// changes.
#[test]
fn a_file_not_kept_for_the_film_is_refused() {
    let (films, kept) = (Folder::new("refuse-film"), Folder::new("refuse-kept"));
    films.put("film.mkv", b"film");
    films.put("1.eng.full.srt", srt(0, 50, 5).as_bytes());
    let film = films.0.join("film.mkv");
    let folder = kept_folder(&kept, &film);
    let other = kept.0.join("ff-1");
    std::fs::create_dir_all(&other).expect("another film's folder");
    for (path, body) in [
        (other.join("1.eng.full.srt"), srt(0, 50, 5).into_bytes()),
        (folder.join("tried"), srt(0, 50, 5).into_bytes()),
        (folder.join("1.eng.full.srt"), Vec::new()),
        (folder.join("2.eng.full.srt"), vec![0xff; 4096]),
        (
            folder.join("3.eng.full.srt"),
            vec![b'a'; (tern_core::subfile::MAX_TEXT_BYTES + 1) as usize],
        ),
    ] {
        std::fs::write(path, body).expect("written");
    }
    let (log, dir) = (text_log(), kept.0.clone());
    let mut t = Test::new(24 * 60, true, move |b, _| {
        b.text = Some(log);
        b.kept = dir;
        b.subtitles = vec![pgs("eng", vec![cue(F, Some(50_000_000), 500, false)])];
    });
    with_subs(&mut t, SubtitleMode::On);
    t.p.open(&film);
    let ev = events_until(&t.rx, &PlayerEvent::Started, Duration::from_secs(10));
    assert!(ev.contains(&PlayerEvent::Started), "{ev:?}");
    assert!(wait_shown(&t.display, Some(500)));
    let before = t.p.status();
    for (path, refusal) in [
        (other.join("1.eng.full.srt"), TrackRefusal::NoSuchTrack),
        (folder.join("tried"), TrackRefusal::NoSuchTrack),
        (films.0.join("1.eng.full.srt"), TrackRefusal::NoSuchTrack),
        (folder.join("1.eng.full.srt"), TrackRefusal::NotPlayable),
        (folder.join("2.eng.full.srt"), TrackRefusal::NotPlayable),
        (folder.join("3.eng.full.srt"), TrackRefusal::NotPlayable),
        (folder.join("9.eng.full.srt"), TrackRefusal::NotPlayable),
    ] {
        t.p.add_subtitle(&path);
        assert_eq!(added(&t).0, Some(Err(refusal)), "{}", path.display());
    }
    let after = t.p.status();
    assert_eq!(after.subtitle_list, before.subtitle_list);
    assert_eq!(after.subtitle, before.subtitle);
    assert_eq!(shown_width(&t.display), Some(500), "what showed still does");
    t.p.stop();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Idle));
}

/// The subtitles kept for a film are listed when it opens, after its own, and none shows by
/// itself.
#[test]
fn kept_subtitles_are_listed_at_the_open_and_not_chosen() {
    let (films, kept) = (Folder::new("list-film"), Folder::new("list-kept"));
    films.put("film.mkv", b"film");
    films.put("film.de.srt", srt(0, 50, 3).as_bytes());
    let film = films.0.join("film.mkv");
    let folder = kept_folder(&kept, &film);
    for (name, letters) in [("2.eng.full.srt", 5), ("10.eng.sdh.A.srt", 7), ("tried", 9)] {
        std::fs::write(folder.join(name), srt(0, 50, letters)).expect("written");
    }
    let (log, dir) = (text_log(), kept.0.clone());
    let mut t = Test::new(24 * 60, true, move |b, _| {
        b.text = Some(log);
        b.kept = dir;
        b.subtitles = vec![pgs("fre", vec![cue(F, Some(50_000_000), 500, false)])];
    });
    t.p.configure(&Settings {
        subtitle_mode: SubtitleMode::On,
        subtitle_languages: vec!["eng".into()],
        ..settings()
    });
    t.p.open(&film);
    let ev = events_until(&t.rx, &PlayerEvent::Started, Duration::from_secs(10));
    assert!(ev.contains(&PlayerEvent::Started), "{ev:?}");
    let st = t.p.status();
    let list: Vec<String> = st.subtitle_list.iter().map(|s| s.describe()).collect();
    assert_eq!(
        list,
        [
            "#2 fre PGS",
            "#3 deu SRT external",
            "#4 eng SRT online",
            "#5 eng SRT SDH online, \"A\""
        ]
    );
    assert_eq!(st.subtitles, "Off", "wanted in English, but not picked");
    t.p.select_subtitles(5);
    assert!(wait_shown(&t.display, Some(70)));
    t.p.stop();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Idle));
}

#[test]
fn a_sup_beside_the_media_is_read_along_with_it() {
    let dir = Folder::new("ext-sup");
    dir.put("film.mkv", b"");
    dir.put("film.sup", b"PG");
    let mut t = Test::new(24 * 60, true, |b, _| {
        b.sup = vec![
            cue(F, Some(30 * F), 200, false),
            cue(3_000_000, Some(9_000_000), 300, false),
            cue(20_000_000, Some(25_000_000), 400, false),
        ];
    });
    with_subs(&mut t, SubtitleMode::On);
    t.p.open(&dir.0.join("film.mkv"));
    let ev = events_until(&t.rx, &PlayerEvent::Started, Duration::from_secs(10));
    assert!(ev.contains(&PlayerEvent::Started), "{ev:?}");
    assert_eq!(t.p.status().subtitles, "#1 (no language) PGS external");
    assert!(wait_shown(&t.display, Some(200)));
    assert!(wait_shown(&t.display, Some(300)));
    // a seek: the .sup seeks too
    t.p.seek(19.0, false);
    assert!(wait_shown(&t.display, Some(400)));
    t.p.stop();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Idle));
}

#[test]
fn a_switch_of_track_shows_the_new_one_at_once() {
    let s = 1_000_000;
    let log = text_log();
    let l = log.clone();
    let mut t = Test::new(24 * 60, true, move |b, _| {
        b.text = Some(l);
        // a cue each half second on each track: the one under the picture started after the
        // key frame a seek goes back to (one a second), so the seek reads it again
        let half = s / 2;
        b.subtitles = vec![
            pgs(
                "eng",
                (2..110)
                    .map(|k| cue(k * half, Some(k * half + half * 9 / 10), 200, false))
                    .collect(),
            ),
            text_track(
                "ger",
                "subrip",
                (2..110)
                    .map(|k| text_cue(k * half, k * half + half * 9 / 10, 7))
                    .collect(),
            ),
        ];
    });
    with_subs(&mut t, SubtitleMode::Off);
    t.started("switch.mkv");
    std::thread::sleep(Duration::from_millis(2500));
    let decoders = t.backend.decoders.load(Ordering::Relaxed);
    for (label, shown) in [
        ("Forced only: #2 eng PGS", None),
        ("#2 eng PGS", Some(200)),
        ("#3 ger SRT", Some(70)),
        ("Off", None),
    ] {
        let t0 = Instant::now();
        t.p.cycle_subtitles();
        assert!(wait_for(&t.p, |s| s.subtitles == label), "{label}");
        assert!(wait_shown(&t.display, shown), "{label}");
        // at once: the cue under the picture shows (a seek back to it), not one read
        // seconds later
        assert!(t0.elapsed() < Duration::from_millis(1500), "{label}");
    }
    // each switch to a stream of the file seeked (the decoder opened again)
    assert!(t.backend.decoders.load(Ordering::Relaxed) >= decoders + 2);
    t.p.stop();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Idle));
}

#[test]
fn the_audio_key_plays_the_next_stream_and_opens_the_sink_again() {
    let mut t = Test::new(24 * 30, true, |b, clock| {
        b.gop = 24;
        b.audio = Some(FakeAudio::ac3(clock.clone()));
        b.audio2 = Some(FakeAudio::aac(clock));
    });
    t.p.configure(&Settings {
        passthrough: vec!["ac3".into()],
        ..settings()
    });
    t.started("two-audio.mkv");
    assert_eq!(t.p.status().audio_tracks, 2);
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(
        t.p.status().audio.map(|a| a.codec.to_lowercase()),
        Some("ac3".into())
    );
    t.p.cycle_audio();
    assert!(wait_for(&t.p, |s| s
        .audio
        .as_ref()
        .is_some_and(
            |a| a.codec.eq_ignore_ascii_case("aac") && a.language == "ger"
        )));
    // the PCM opened again, decoded this time, never two at once; and it plays
    assert!(wait_until(|| t.audio().pcm().opens >= 2));
    let written = t.audio().pcm().written;
    std::thread::sleep(Duration::from_millis(800));
    {
        let p = t.audio().pcm();
        assert_eq!(p.most_open, 1);
        assert!(p.outputs[0].starts_with("pass AC3"), "{:?}", p.outputs);
        assert!(p.outputs[1].starts_with("pcm 48000 Hz"), "{:?}", p.outputs);
        assert!(p.written > written, "the new stream plays");
    }
    assert_eq!(t.p.status().state, PlayerState::Playing);
    // and back to the first
    t.p.cycle_audio();
    assert!(wait_for(&t.p, |s| s
        .audio
        .as_ref()
        .is_some_and(
            |a| a.codec.eq_ignore_ascii_case("ac3") && a.passthrough
        )));
    t.p.stop();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Idle));
}

/// The audio key while the new sink takes its time to open (ALSA's does): the demuxer reads
/// the new stream from the picture only once the sink takes its packets, so the new sound
/// starts at the picture, not seconds after it.
#[test]
fn the_audio_key_starts_the_new_stream_at_the_picture() {
    let mut t = Test::new(24 * 30, true, |b, clock| {
        b.gop = 24;
        b.audio = Some(FakeAudio {
            open_delay: Duration::from_millis(300),
            ..FakeAudio::ac3(clock.clone())
        });
        b.audio2 = Some(FakeAudio::aac(clock));
    });
    t.p.configure(&Settings {
        passthrough: vec!["ac3".into()],
        ..settings()
    });
    t.started("two-audio.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_secs(1)));
    let at = t.p.status().position.as_micros() as i64;
    t.p.cycle_audio();
    assert!(wait_until(|| t.audio().pcm().opens >= 2));
    assert!(wait_for(&t.p, |s| s.position.as_micros() as i64 > at + 1_500_000));
    let pcm = t.audio().pcm();
    let first = pcm.packed.get(pcm.packed_at_open[1]).copied();
    // the switch seeks back to the picture, which the status's position (published every
    // 200 ms) trails a little
    assert!(
        first.is_some_and(|f| f > at - 100_000 && f < at + 600_000),
        "the new stream starts at {first:?}, the picture was at {at}"
    );
    drop(pcm);
    t.p.stop();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Idle));
}

#[test]
fn control_messages_and_a_files_events_reach_a_text_thread_that_is_behind() {
    use crate::text::{self, MAX_HELD, MAX_MESSAGES, Recv, TextMsg};
    use tern_core::subtitle::TextEvent;
    let ev = |t: i64| TextEvent {
        start_us: t,
        end_us: Some(t + 1),
        ass: "0,0,Default,,0,0,0,,x".into(),
    };
    let reset = |epoch, keep| TextMsg::Reset {
        epoch,
        generation: epoch,
        at_us: 0,
        keep,
    };
    let (feed, rx) = text::channel();
    // a text thread stuck in one render: the queue fills with a stream's events
    for i in 0..MAX_MESSAGES {
        feed.send(TextMsg::Events(vec![ev(i as i64)]));
    }
    // then a seek, more events, a switch to a file beside the media (all its events in one
    // message), and a seek in it: none waits more than once, none of these is lost
    let t0 = Instant::now();
    feed.send(reset(1, false));
    for i in 0..MAX_HELD * 2 {
        feed.send(TextMsg::Events(vec![ev(i as i64)]));
    }
    feed.send(TextMsg::Off);
    feed.send(TextMsg::Track {
        header: "h".into(),
        styled: false,
        fonts: Vec::new(),
    });
    feed.send(reset(2, true));
    feed.send(TextMsg::Events((0..20_000).map(ev).collect()));
    feed.send(reset(3, true));
    assert!(
        t0.elapsed() < Duration::from_millis(500),
        "{:?}",
        t0.elapsed()
    );
    let mut got = Vec::new();
    loop {
        match rx.recv(Duration::ZERO) {
            Recv::Msg(m) => got.push(m),
            Recv::Empty => break,
            Recv::Closed => panic!("closed"),
        }
    }
    // the queue's first, in order, then what was held: the moot ones gone
    assert_eq!(got.len(), MAX_MESSAGES + 3, "{:?}", &got[MAX_MESSAGES..]);
    assert!(
        got[..MAX_MESSAGES]
            .iter()
            .enumerate()
            .all(|(i, m)| matches!(m, TextMsg::Events(v) if v[0].start_us == i as i64))
    );
    assert!(matches!(got[MAX_MESSAGES], TextMsg::Track { .. }));
    assert!(matches!(&got[MAX_MESSAGES + 1], TextMsg::Events(v) if v.len() == 20_000));
    assert!(matches!(
        got[MAX_MESSAGES + 2],
        TextMsg::Reset {
            epoch: 3,
            keep: true,
            ..
        }
    ));
    // the stream's events past the held cap (the seek's reset holds one place) were
    // counted, before the switch made the rest moot
    assert_eq!(rx.dropped(), (MAX_HELD * 2 - (MAX_HELD - 1)) as u64);
    // once the thread caught up, messages go through the queue again, in order
    feed.send(reset(4, false));
    assert!(matches!(
        rx.recv(Duration::ZERO),
        Recv::Msg(TextMsg::Reset { epoch: 4, .. })
    ));
    // closed: nothing is held or said
    rx.close();
    feed.send(TextMsg::Off);
    assert!(matches!(rx.recv(Duration::ZERO), Recv::Closed));
}

// --- what the player reports (ADR-0011, step 7: the core's sessions take it) ---

/// Every file's events begin with `Opening`; each way a file fails is reported with its kind,
/// and a failed audio output with the fallback taken.
#[test]
fn each_failure_is_reported_with_its_kind() {
    use tern_core::status::{FailureKind, Fallback};
    let failed = |ev: &[PlayerEvent]| match ev.last() {
        Some(PlayerEvent::Failed(f)) => Some(f.kind),
        _ => None,
    };
    let (mut p, _display, _backend, rx) = setup(10);
    for (name, kind) in [
        ("bad.broken", FailureKind::NotMedia),
        ("film.sup", FailureKind::NoVideo),
    ] {
        p.open(Path::new(name));
        let ev = events_until(&rx, &PlayerEvent::Ended, Duration::from_secs(10));
        assert_eq!(ev.first(), Some(&PlayerEvent::Opening), "{name}: {ev:?}");
        assert_eq!(failed(&ev), Some(kind), "{name}: {ev:?}");
    }
    let mut t = Test::new(96, false, |b, _| b.bad_frames = (5..60).collect());
    t.p.open(Path::new("film.mkv"));
    let ev = events_until(&t.rx, &PlayerEvent::Ended, Duration::from_secs(20));
    assert_eq!(failed(&ev), Some(FailureKind::Decoder), "{ev:?}");
    // a decoder that won't open: no decoder for the format, or one that failed (its number)
    for (codec, kind, errno) in [
        ("unsupported", FailureKind::VideoUnsupported, None),
        ("busy", FailureKind::Decoder, Some(16)),
    ] {
        let mut t = Test::new(48, false, |b, _| b.codec = codec);
        t.p.open(Path::new("film.mkv"));
        let ev = events_until(&t.rx, &PlayerEvent::Ended, Duration::from_secs(10));
        assert!(
            matches!(ev.last(), Some(PlayerEvent::Failed(f)) if f.kind == kind && f.errno == errno),
            "{codec}: {ev:?}"
        );
    }
    let mut t = Test::with_audio(72, 24, FakeAudio::truehd);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(300)));
    t.audio().pcm().fail_at_us = Some(t.display.now_us());
    let ev = events_until(&t.rx, &PlayerEvent::Ended, Duration::from_secs(15));
    assert_eq!(ev.last(), Some(&PlayerEvent::Ended), "it plays on: {ev:?}");
    assert!(
        ev.iter().any(|e| matches!(
            e,
            PlayerEvent::Fallback(f, Fallback::Silent) if f.kind == FailureKind::AudioSink
        )),
        "{ev:?}"
    );
    // a mode the TV refuses: the UI's mode instead; and when that is refused too, a failure
    let t = Test::new(48, false, |_, _| {});
    t.fake
        .lock()
        .unwrap()
        .refuse_modes
        .push((1920, 1080, 74176));
    let mut p = t.p;
    p.open(Path::new("film.mkv"));
    let ev = events_until(&t.rx, &PlayerEvent::Started, Duration::from_secs(10));
    assert!(
        ev.iter().any(|e| matches!(
            e,
            PlayerEvent::Fallback(f, Fallback::UiMode) if f.kind == FailureKind::ModeRefused
        )),
        "{ev:?}"
    );
    assert_eq!(ev.last(), Some(&PlayerEvent::Started), "{ev:?}");
    p.stop();
    t.fake
        .lock()
        .unwrap()
        .refuse_modes
        .push((1920, 1080, 148500));
    p.open(Path::new("film.mkv"));
    let ev = events_until(&t.rx, &PlayerEvent::Ended, Duration::from_secs(10));
    assert_eq!(failed(&ev), Some(FailureKind::ModeRefused), "{ev:?}");
}

// The status as data (ADR-0011's step 9): each delivery kind and decode path, typed, and the
// track commands answered in order.

/// What the next track command's answer was.
fn track_done(t: &Test) -> Option<Result<TrackKind, TrackRefusal>> {
    let end = Instant::now() + Duration::from_secs(10);
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match t.rx.recv_timeout(left) {
            Ok(PlayerEvent::TrackDone(done)) => return Some(done),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    None
}

#[test]
fn the_status_says_typed_how_the_audio_goes_out() {
    // passed through
    let mut t = Test::with_audio(48, 24, FakeAudio::ac3);
    t.started("film.mkv");
    let st = t.p.status();
    let a = st.audio.clone().expect("audio info");
    let index = a.track.expect("a track plays");
    assert!(matches!(
        a.delivery,
        Some(AudioDelivery::Passthrough(w)) if w.codec == Codec::Ac3
    ));
    assert_eq!((a.failed, a.by_request), (None, false));
    assert_eq!(st.audio_list.len(), 1);
    assert_eq!(st.audio_list[0].stream.index, index);
    assert!(matches!(
        st.audio_list[0].playable,
        Playable::Passthrough {
            not_whole: None,
            ..
        }
    ));
    let v = st.video.clone().expect("video info");
    assert_eq!(v.decoding, Some(Decoding::Hardware));
    let o = st.output.clone().expect("the output");
    assert_eq!(
        (o.dynamic, o.asked_dynamic, o.sdr),
        (Dynamic::Sdr, Dynamic::Sdr, None)
    );
    assert_eq!(o.mode, o.asked);
    // the mode's exact rate (its pixel clock over its pixels), 23.976 Hz to the mHz
    let millihertz = o
        .mode
        .refresh
        .map(|(num, den)| (num * 1000 + den / 2) / den);
    assert_eq!(millihertz, Some(23976), "{:?}", o.mode);
    t.ended(Duration::from_secs(15));
    assert_eq!(t.p.status().output, None, "the output is the UI's again");

    // decoded, folded to stereo, and why not passed through
    let mut t = Test::with_audio(48, 24, FakeAudio::ac3);
    t.p.configure(&Settings {
        passthrough: Vec::new(),
        ..settings()
    });
    t.started("film.mkv");
    let st = t.p.status();
    let downmix = Downmix {
        from: Layout { main: 5, lfe: 1 },
        to: Layout { main: 2, lfe: 0 },
    };
    assert_eq!(
        st.audio.and_then(|a| a.delivery),
        Some(AudioDelivery::Decoded {
            rate: 48000,
            channels: 2,
            downmix: Some(downmix)
        })
    );
    assert!(matches!(
        st.audio_list[0].playable,
        Playable::Decoded {
            not_passed: Some(PassRefusal {
                why: NotPassed::AllOff,
                core: None
            })
        }
    ));
    t.ended(Duration::from_secs(15));

    // the output failing: silent, the delivery as it was meant
    let mut t = Test::with_audio(72, 24, FakeAudio::truehd);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(300)));
    t.audio().pcm().fail_at_us = Some(t.display.now_us());
    t.ended(Duration::from_secs(15));
    let a = t.p.status().audio.expect("audio info");
    assert_eq!(a.failed, Some(None), "{a:?}");
    assert!(matches!(
        a.delivery,
        Some(AudioDelivery::Passthrough(w)) if w.codec == Codec::TrueHd
    ));
}

#[test]
fn the_status_says_typed_how_the_video_is_decoded() {
    let mut t = Test::new(48, true, |b, _| {
        b.software = true;
    });
    t.started("clip.mkv");
    assert!(wait_for(&t.p, |s| matches!(
        s.video.as_ref().and_then(|v| v.decoding.clone()),
        Some(Decoding::Software(SoftwareDecoding {
            conversion: Some(Conversion::Copied),
            deinterlacing: false,
            ..
        }))
    )));
    let v = t.p.status().video.expect("video info");
    assert_eq!(
        v.decoder, "software fake, 4 threads",
        "the log's words stay"
    );
    t.ended(Duration::from_secs(15));
}

#[test]
fn track_commands_are_answered_in_order() {
    let mut t = Test::new(24 * 30, true, |b, clock| {
        b.gop = 24;
        b.audio = Some(FakeAudio::ac3(clock.clone()));
        b.audio2 = Some(FakeAudio::aac(clock));
        b.subtitles = vec![pgs("eng", vec![cue(5 * F, Some(50 * F), 100, false)])];
    });
    t.started("two-audio.mkv");
    let st = t.p.status();
    let (first, second) = (st.audio_list[0].stream.index, st.audio_list[1].stream.index);
    let sub = st.subtitle_list[0].index;
    assert_eq!(st.audio.as_ref().and_then(|a| a.track), Some(first));
    assert!(st.subtitle.is_some_and(|s| !s.by_request));

    t.p.select_audio(99);
    assert_eq!(track_done(&t), Some(Err(TrackRefusal::NoSuchTrack)));
    t.p.select_audio(sub);
    assert_eq!(
        track_done(&t),
        Some(Err(TrackRefusal::NoSuchTrack)),
        "a subtitle's"
    );
    t.p.select_audio(second);
    assert_eq!(track_done(&t), Some(Ok(TrackKind::Audio)));
    let a = t.p.status().audio.expect("audio info");
    assert_eq!((a.track, a.by_request), (Some(second), true));

    t.p.select_subtitles(first);
    assert_eq!(
        track_done(&t),
        Some(Err(TrackRefusal::NoSuchTrack)),
        "an audio's"
    );
    t.p.select_subtitles(sub);
    assert_eq!(track_done(&t), Some(Ok(TrackKind::Subtitles)));
    let s = t.p.status().subtitle.expect("subtitle info");
    assert_eq!((s.selection, s.by_request), (Selection::Stream(sub), true));
    t.p.set_subtitle_mode(SubtitleMode::Off);
    assert_eq!(track_done(&t), Some(Ok(TrackKind::Subtitles)));
    assert_eq!(
        t.p.status().subtitle.map(|s| s.selection),
        Some(Selection::Off)
    );
    // the keys' cycles are answered too
    t.p.cycle_subtitles();
    assert_eq!(track_done(&t), Some(Ok(TrackKind::Subtitles)));
    t.p.cycle_audio();
    assert_eq!(track_done(&t), Some(Ok(TrackKind::Audio)));
    t.p.stop();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Idle));
    // no file: no tracks
    t.p.select_audio(first);
    assert_eq!(track_done(&t), Some(Err(TrackRefusal::NoSuchTrack)));
}

// ---- keep-alive: the PCM runs on through pauses and seeks ----

/// One piece of a kept-alive wire: a burst of the stream (with the packet's time the fake
/// writes after the preamble), a pause burst, or a zero frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Piece {
    Burst { at: u64, pts: i64 },
    Pause { at: u64 },
    Zero { at: u64 },
}

/// The wire cut into pieces, checking the IEC 61937 framing: every byte belongs to a
/// stream burst of `burst_frames`, a pause burst of `pause_frames` (Pc 3, Pd 32 bits, the
/// gap in the stream's sample periods, then zeros), or a zero frame; anything else fails
/// the test. The gap a burst gives is its period's frames, a quarter of them on a wire at
/// four times the stream's rate (HBR's 8 channels, E-AC3).
fn pieces(p: &FakePcm, burst_frames: u64, pause_frames: u64, data_type: u16) -> Vec<Piece> {
    let fb = p.frame_bytes;
    let w = &p.wire;
    let word = |i: usize| u16::from_le_bytes([w[i], w[i + 1]]);
    let (mut i, mut at, mut out) = (0usize, 0u64, Vec::new());
    while i + fb <= w.len() {
        if i + 10 > w.len() {
            // the wire read while it is written may end inside a preamble (a write stops
            // anywhere): nothing more to read
            break;
        }
        if word(i) == 0xf872 && word(i + 2) == 0x4e1f {
            match word(i + 4) {
                3 => {
                    assert_eq!(word(i + 6), 32, "a pause burst's Pd at frame {at}");
                    let per_sample = if fb == 16 || data_type == 21 { 4 } else { 1 };
                    let gap = (pause_frames as usize / per_sample).max(1);
                    assert_eq!(usize::from(word(i + 8)), gap, "the gap at frame {at}");
                    let rest = w.get(i + 10..(i + pause_frames as usize * fb).min(w.len()));
                    assert!(
                        rest.is_some_and(|r| r.iter().all(|&b| b == 0)),
                        "a pause burst's period not zeros after its payload at frame {at}"
                    );
                    out.push(Piece::Pause { at });
                    (i, at) = (i + pause_frames as usize * fb, at + pause_frames);
                }
                t if t == data_type => {
                    let Some(b) = w.get(i + 8..i + 16) else {
                        break;
                    };
                    let pts = i64::from_le_bytes(b.try_into().unwrap_or_default());
                    out.push(Piece::Burst { at, pts });
                    (i, at) = (i + burst_frames as usize * fb, at + burst_frames);
                }
                t => panic!("a burst of type {t} at frame {at}"),
            }
        } else {
            assert!(
                w[i..i + fb].iter().all(|&b| b == 0),
                "neither a burst nor silence at frame {at} (after {:?}): {:02x?}",
                out.last(),
                &w[i..(i + 16).min(w.len())]
            );
            out.push(Piece::Zero { at });
            (i, at) = (i + fb, at + 1);
        }
    }
    out
}

/// A wire read while it is written ends where the last write stopped, inside a burst's
/// preamble too: that is no tear.
#[test]
fn a_wire_read_mid_write_may_end_inside_a_preamble() {
    let preamble = [0x72, 0xf8, 0x1f, 0x4e, 0x01, 0x00, 0x40, 0x00];
    for cut in [4, 8] {
        let mut p = FakePcm::default();
        p.frame_bytes = 4;
        p.wire = vec![0; 12];
        p.wire.extend_from_slice(&preamble[..cut]);
        let read = pieces(&p, AC3.0, 3, AC3.1);
        assert!(
            !read.is_empty() && read.iter().all(|x| matches!(x, Piece::Zero { .. })),
            "cut after {cut} bytes: {read:?}"
        );
    }
}

/// The stream's time at wire frame `frame`, when a burst of the stream plays there.
fn media_at(pieces: &[Piece], frame: u64, burst_frames: u64, rate: u64) -> Option<i64> {
    pieces.iter().rev().find_map(|p| match *p {
        Piece::Burst { at, pts } if at <= frame && frame < at + burst_frames => {
            Some(pts + ((frame - at) * 1_000_000 / rate) as i64)
        }
        _ => None,
    })
}

/// Where the wire plays now against the clock the player published: the sound and the
/// picture in step, within `ms` (`None`: idle or silence plays now).
fn out_of_step(t: &Test, burst_frames: u64, data_type: u16) -> Option<i64> {
    let st = t.p.status();
    let now = (t.audio().clock)();
    let mut p = t.audio().pcm();
    let played = p.played_at(now);
    let rate = u64::from(p.rate);
    // a pause burst's period: four 8-channel frames on HBR (MAT, IEC 61937 type 22, whose
    // idle fill is pause bursts by default), three frames for AC3
    let pause_frames = if data_type == 22 { 4 } else { 3 };
    let pieces = pieces(&p, burst_frames, pause_frames, data_type);
    let heard = media_at(&pieces, played, burst_frames, rate)?;
    let at = st.position_at?.as_micros() as i64;
    let seen = st.position.as_micros() as i64 + (now - at);
    Some(heard - seen)
}

fn kept_alive(c: Clock) -> FakeAudio {
    FakeAudio {
        keep_alive: true,
        can_pause: false,
        ..FakeAudio::ac3(c)
    }
}

/// AC3: 1536 frames a burst, IEC 61937 data type 1.
const AC3: (u64, u16) = (1536, 1);

#[test]
fn a_pause_kept_alive_sends_pause_bursts_and_resumes_in_step() {
    let mut t = Test::with_audio(24 * 8, 24, kept_alive);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(1200)));
    let before = t.p.status().position;
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    std::thread::sleep(Duration::from_millis(600));
    let paused = t.p.status().position;
    // the picture stops where the sound does: what a rewind keeps queued (10 ms) and a burst
    // after the key at most, and the time the key takes to reach the audio thread
    assert!(
        paused >= before && paused - before < Duration::from_millis(10 + 32 + 30),
        "{before:?} {paused:?}"
    );
    {
        let p = t.audio().pcm();
        assert!(
            p.idle_written > 0 && p.rewinds >= 1,
            "{} {}",
            p.idle_written,
            p.rewinds
        );
        // no stream audio plays past the pause: the last burst before the idle ends there
        let pieces = pieces(&p, AC3.0, 3, AC3.1);
        let last = pieces.iter().rev().find_map(|x| match x {
            Piece::Burst { pts, .. } => Some(*pts),
            _ => None,
        });
        assert_eq!(last.map(|v| v + 32_000), Some(paused.as_micros() as i64));
    }
    t.p.play();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
        && s.position > paused + Duration::from_millis(400)));
    let off = out_of_step(&t, AC3.0, AC3.1);
    assert!(
        off.is_some_and(|o| o.abs() <= 3_000),
        "sound against picture: {off:?} µs"
    );
    t.ended(Duration::from_secs(15));
    let p = t.audio().pcm();
    assert_eq!(
        (p.starts, p.resets, p.empty_starts),
        (1, 0, 0),
        "never dropped"
    );
    // each burst of the stream once, in order, across the pause; pause bursts between
    let pieces = pieces(&p, AC3.0, 3, AC3.1);
    let pts: Vec<i64> = pieces
        .iter()
        .filter_map(|x| match x {
            Piece::Burst { pts, .. } => Some(*pts),
            _ => None,
        })
        .collect();
    assert!(pts.windows(2).all(|w| w[1] - w[0] == 32_000), "{pts:?}");
    assert!(pieces.iter().any(|x| matches!(x, Piece::Pause { .. })));
    assert_eq!(t.p.status().counters.audio_underruns, 0);
}

#[test]
fn a_seek_kept_alive_keeps_the_pcm_and_the_sound_in_step() {
    let mut t = Test::with_audio(24 * 8, 24, kept_alive);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(1000)));
    t.p.seek(4.0, false);
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
        && s.position > Duration::from_millis(4400)));
    let off = out_of_step(&t, AC3.0, AC3.1);
    assert!(
        off.is_some_and(|o| o.abs() <= 3_000),
        "after the seek: {off:?} µs"
    );
    // and paused, a seek, then play
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    t.p.seek(2.0, false);
    std::thread::sleep(Duration::from_millis(400));
    t.p.play();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
        && s.position > Duration::from_millis(2400)
        && s.position < Duration::from_millis(4000)));
    let off = out_of_step(&t, AC3.0, AC3.1);
    assert!(
        off.is_some_and(|o| o.abs() <= 3_000),
        "after a paused seek: {off:?} µs"
    );
    // no frame dropped or repeated through it all (the end holds the last frame while the
    // fake's audio plays on: counted before)
    let c = t.p.status().counters;
    assert!((c.dropped == 0 && c.repeated == 0) || c.late > 0, "{c:?}");
    t.ended(Duration::from_secs(15));
    let p = t.audio().pcm();
    assert_eq!(
        (p.starts, p.resets, p.empty_starts),
        (1, 0, 0),
        "never dropped"
    );
    let pieces = pieces(&p, AC3.0, 3, AC3.1);
    // the stream's bursts run on in order but at the seeks, where pause bursts come between
    let mut jumps = 0;
    let mut last: Option<i64> = None;
    for x in &pieces {
        if let Piece::Burst { pts, .. } = x {
            if last.is_some_and(|l| pts - l != 32_000) {
                jumps += 1;
            }
            last = Some(*pts);
        }
    }
    assert!((1..=2).contains(&jumps), "{jumps}");
}

#[test]
fn the_keep_alive_limit_drops_the_pcm_as_before() {
    let s = Settings {
        audio_keep_alive: KeepAlive::Minutes(0),
        ..settings()
    };
    let mut t = Test::new_with(24 * 6, true, s, |b, c| {
        b.gop = 24;
        b.audio = Some(kept_alive(c));
    });
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(800)));
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    std::thread::sleep(Duration::from_millis(300));
    {
        let p = t.audio().pcm();
        assert_eq!(p.resets, 1, "dropped at the limit");
        assert_eq!(p.state, FakePcmState::Prepared);
    }
    t.p.play();
    t.ended(Duration::from_secs(15));
    let p = t.audio().pcm();
    assert_eq!(p.starts, 2, "started again at play");
}

/// The TV's standby while paused (`PlayerControl::release_audio`): the PCM kept alive is
/// dropped at once, so the sound system may sleep, and stays so while the file stays paused;
/// the next play starts it again as after a pause without keep-alive; a pause after that
/// keeps it alive again.
#[test]
fn a_release_while_paused_drops_the_pcm_until_the_next_play() {
    let mut t = Test::with_audio(24 * 8, 24, kept_alive);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(800)));
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    std::thread::sleep(Duration::from_millis(200));
    {
        let p = t.audio().pcm();
        assert_eq!(
            (p.resets, p.state),
            (0, FakePcmState::Running),
            "kept alive"
        );
        assert!(p.idle_written > 0);
    }
    t.p.release_audio();
    assert_eq!(t.p.dropped(), None);
    std::thread::sleep(Duration::from_millis(300));
    let idle = {
        let p = t.audio().pcm();
        assert_eq!((p.resets, p.state), (1, FakePcmState::Prepared), "dropped");
        p.idle_written
    };
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(t.audio().pcm().idle_written, idle, "no idle fill after it");
    // the TV on again and the person's play: the audio starts again with the stream after
    // the pause (how it joins the clock is a cold start's, as after the limit: the fake's
    // wire can't place it, keeping what a reset dropped)
    let paused = t.p.status().position;
    let packed = t.audio().pcm().packed.len();
    t.p.play();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
        && s.position > paused + Duration::from_millis(800)));
    {
        let p = t.audio().pcm();
        assert_eq!(
            (p.starts, p.state),
            (2, FakePcmState::Running),
            "started again"
        );
        let after = &p.packed[packed..];
        assert!(
            after.len() > 10
                && after
                    .iter()
                    .all(|&pts| pts >= paused.as_micros() as i64 - 32_000),
            "the stream from the pause on: {after:?}"
        );
    }
    // a pause after that play keeps it alive again
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    std::thread::sleep(Duration::from_millis(200));
    {
        let p = t.audio().pcm();
        assert_eq!(
            (p.resets, p.state),
            (1, FakePcmState::Running),
            "kept alive"
        );
        assert!(p.idle_written > idle);
    }
    t.p.play();
    t.ended(Duration::from_secs(15));
    assert_eq!(t.p.status().counters.audio_underruns, 0);
}

/// Keep-alive off: a pause and a seek go as before, on a sink that could keep alive and on
/// one that can't: no idle fill, no rewind, the same drops and starts.
#[test]
fn keep_alive_off_pauses_and_seeks_as_before() {
    let run = |keep: bool| {
        let s = Settings {
            audio_keep_alive: KeepAlive::Off,
            ..settings()
        };
        let mut t = Test::new_with(24 * 6, true, s, |b, c| {
            b.gop = 24;
            b.audio = Some(FakeAudio {
                keep_alive: keep,
                ..kept_alive(c)
            });
        });
        t.started("film.mkv");
        assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(800)));
        t.p.pause();
        assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
        std::thread::sleep(Duration::from_millis(200));
        t.p.play();
        assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
            && s.position > Duration::from_millis(1500)));
        t.p.seek(4.0, false);
        t.ended(Duration::from_secs(15));
        let p = t.audio().pcm();
        // the stream's bursts only (the wire is kept by a sink that could keep alive): no
        // pause burst's preamble on it. Not `pieces`: without keep-alive each drop leaves a
        // burst cut short (written, never played), which its framing can't step over
        let (w, fb) = (&p.wire, p.frame_bytes.max(1));
        let pause_burst = |i: usize| w[i..i + 6] == [0x72, 0xf8, 0x1f, 0x4e, 3, 0];
        assert!(!keep || !(0..w.len().saturating_sub(5)).step_by(fb).any(pause_burst));
        (p.starts, p.resets, p.rewinds, p.idle_written, p.hw_pauses)
    };
    let (with, without) = (run(true), run(false));
    assert_eq!(with, without);
    assert_eq!((with.2, with.3), (0, 0), "{with:?}");
    assert_eq!((with.0, with.1), (3, 2), "{with:?}");
}

#[test]
fn an_underrun_while_kept_alive_starts_the_idle_fill_again() {
    let mut t = Test::with_audio(24 * 6, 24, kept_alive);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(800)));
    t.p.pause();
    // the audio thread has taken the pause: the stream's audio taken back, idle fill fed
    assert!(wait_until(|| {
        let p = t.audio().pcm();
        p.rewinds >= 1 && p.idle_written > 0
    }));
    let now = (t.audio().clock)();
    t.audio().pcm().xrun_at_us = Some(now);
    // each underrun recovered once and fed again, never reset (a loaded machine may also
    // run the fake's 40 ms of idle dry by itself: the same path, counted the same)
    let fed_again = wait_until(|| {
        let p = t.audio().pcm();
        p.xrun_at_us.is_none()
            && p.underruns >= 1
            && p.recovers == p.underruns
            && p.starts == p.underruns + 1
            && p.state == FakePcmState::Running
    });
    let underruns = {
        let p = t.audio().pcm();
        assert!(
            fed_again && p.resets == 0,
            "{} underruns, {} recovers, {} starts, {} resets, {:?}",
            p.underruns,
            p.recovers,
            p.starts,
            p.resets,
            p.state
        );
        u64::from(p.underruns)
    };
    // counted by the player too (its status is published as the presenter goes on)
    assert!(wait_for(&t.p, |s| s.counters.audio_underruns >= underruns));
    t.p.play();
    t.ended(Duration::from_secs(15));
    assert_eq!(t.audio().pcm().resets, 0);
}

/// The stream's bursts on the wire, by their packets' times.
fn burst_times(p: &FakePcm) -> Vec<i64> {
    pieces(p, AC3.0, 3, AC3.1)
        .iter()
        .filter_map(|x| match x {
            Piece::Burst { pts, .. } => Some(*pts),
            _ => None,
        })
        .collect()
}

/// An underrun at the resume of a pause kept alive, as the stream's audio is written behind
/// the idle fill (after `writes_first` of its writes): the keep-alive goes on from idle fill
/// again and the stream follows it in step, each burst once, where the cold path would play
/// the audio taken back at the pause as a new run's, with the clock ahead of the sound by it.
fn underrun_at_a_resume(writes_first: u32) {
    let mut t = Test::with_audio(24 * 8, 24, kept_alive);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(1200)));
    t.p.pause();
    assert!(wait_until(|| {
        let p = t.audio().pcm();
        p.rewinds >= 1 && p.idle_written > 0
    }));
    let paused = t.p.status().position;
    {
        let mut p = t.audio().pcm();
        p.xrun_at_audio_write = true;
        p.audio_writes_before_xrun = writes_first;
    }
    t.p.play();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
        && s.position > paused + Duration::from_millis(600)));
    let off = out_of_step(&t, AC3.0, AC3.1);
    assert!(
        off.is_some_and(|o| o.abs() <= 3_000),
        "sound against picture: {off:?} µs"
    );
    {
        let p = t.audio().pcm();
        assert!(!p.xrun_at_audio_write, "the underrun came");
        assert_eq!((p.underruns, p.recovers, p.resets), (1, 1, 0));
    }
    t.ended(Duration::from_secs(15));
    let pts = burst_times(&t.audio().pcm());
    assert!(pts.windows(2).all(|w| w[1] - w[0] == 32_000), "{pts:?}");
    assert_eq!(t.p.status().counters.audio_underruns, 1);
}

#[test]
fn an_underrun_as_a_resume_writes_the_stream_keeps_it_in_step() {
    underrun_at_a_resume(0);
}

/// The same once the stream's first burst went out: it played before the PCM ran dry and is
/// counted, so the stream goes on from the next burst, in step.
#[test]
fn an_underrun_after_a_resumes_first_burst_keeps_it_in_step() {
    underrun_at_a_resume(1);
}

/// A resume whose stream ran the PCM dry once, paused again before the retry: the next
/// resume's one underrun is a first again, retried from idle fill and kept alive (a failure
/// left over from before the pause used to give up at once, resetting the sink).
#[test]
fn a_failure_before_a_pause_doesnt_count_at_the_next_resume() {
    let mut t = Test::with_audio(24 * 8, 24, kept_alive);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(1000)));
    t.p.pause();
    assert!(wait_until(|| {
        let p = t.audio().pcm();
        p.rewinds >= 1 && p.idle_written > 0
    }));
    // the resume's stream runs the PCM dry, and the writer waits there until the file is
    // paused again
    {
        let mut p = t.audio().pcm();
        p.xrun_at_audio_write = true;
        p.hold_at_xrun = true;
    }
    t.p.play();
    assert!(wait_until(|| t.audio().pcm().underruns >= 1), "the first");
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    t.audio().pcm().hold_at_xrun = false;
    assert!(wait_until(|| {
        let p = t.audio().pcm();
        p.recovers == 1 && p.starts == 2 && p.state == FakePcmState::Running
    }));
    // the next resume, one underrun
    let from = t.p.status().position;
    t.audio().pcm().xrun_at_audio_write = true;
    t.p.play();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
        && s.position > from + Duration::from_millis(600)));
    {
        let p = t.audio().pcm();
        assert!(!p.xrun_at_audio_write, "the second came");
        assert_eq!(
            (p.underruns, p.recovers, p.resets),
            (2, 2, 0),
            "retried, never reset"
        );
    }
    let off = out_of_step(&t, AC3.0, AC3.1);
    assert!(
        off.is_some_and(|o| o.abs() <= 3_000),
        "sound against picture: {off:?} µs"
    );
    t.ended(Duration::from_secs(15));
    let pts = burst_times(&t.audio().pcm());
    assert!(pts.windows(2).all(|w| w[1] - w[0] == 32_000), "{pts:?}");
}

/// A rewind at a pause that takes back less than asked cuts a burst: its rest plays out
/// before the idle fill, and the picture stops where it ends, with the sound; the resume
/// (its rewind short too) is in step.
#[test]
fn a_pause_whose_rewind_cuts_a_burst_stops_the_picture_after_it() {
    let mut t = Test::with_audio(24 * 8, 24, kept_alive);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(1200)));
    // a third of a burst (10.7 ms)
    t.audio().pcm().rewind_short = 512;
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    std::thread::sleep(Duration::from_millis(300));
    let paused = t.p.status().position;
    let last = burst_times(&t.audio().pcm()).last().copied();
    assert_eq!(last.map(|v| v + 32_000), Some(paused.as_micros() as i64));
    t.p.play();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
        && s.position > paused + Duration::from_millis(400)));
    let off = out_of_step(&t, AC3.0, AC3.1);
    assert!(
        off.is_some_and(|o| o.abs() <= 3_000),
        "sound against picture: {off:?} µs"
    );
    t.ended(Duration::from_secs(15));
    let pts = burst_times(&t.audio().pcm());
    assert!(pts.windows(2).all(|w| w[1] - w[0] == 32_000), "{pts:?}");
    assert_eq!(t.p.status().counters.audio_underruns, 0);
}

/// The audio thread late after each rewind (as if preempted between taking the PCM back and
/// its next write) by more than the fake's margin: what a rewind keeps queued covers it, so
/// neither a pause, a resume nor a seek runs the PCM dry.
#[test]
fn a_writer_late_after_a_rewind_never_runs_the_pcm_dry() {
    let mut t = Test::with_audio(24 * 8, 24, kept_alive);
    t.audio().pcm().late_after_rewind_us = 3_000;
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(1000)));
    t.p.pause();
    assert!(wait_until(|| t.audio().pcm().rewinds >= 1), "the pause's");
    t.p.play();
    assert!(wait_until(|| t.audio().pcm().rewinds >= 2), "the resume's");
    t.p.seek(4.0, false);
    // the seek's, then its resume's
    assert!(wait_until(|| t.audio().pcm().rewinds >= 4), "the seek's");
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
        && s.position > Duration::from_millis(4400)));
    let off = out_of_step(&t, AC3.0, AC3.1);
    assert!(
        off.is_some_and(|o| o.abs() <= 3_000),
        "sound against picture: {off:?} µs"
    );
    {
        // (at the file's end the fake PCM runs dry: counted after this)
        let p = t.audio().pcm();
        assert_eq!(
            (p.underruns, p.recovers, p.starts, p.resets),
            (0, 0, 1, 0),
            "never ran dry"
        );
    }
    t.ended(Duration::from_secs(15));
    assert_eq!(t.p.status().counters.audio_underruns, 0);
}

/// A writer later after each rewind than a seek's rewind keeps queued (40 ms): the PCM runs
/// dry every time the stream's audio would go on after a seek's idle fill. After two tries
/// the keep-alive gives way to a cold start, so the sound comes back, in step, instead of
/// trying for ever.
#[test]
fn a_seek_whose_audio_cant_go_on_after_idle_gives_way_to_a_cold_start() {
    let mut t = Test::with_audio(24 * 8, 24, kept_alive);
    t.audio().pcm().late_after_rewind_us = 60_000;
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(1000)));
    t.p.seek(4.0, false);
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
        && s.position > Duration::from_millis(4600)));
    let off = out_of_step(&t, AC3.0, AC3.1);
    assert!(
        off.is_some_and(|o| o.abs() <= 3_000),
        "sound against picture: {off:?} µs"
    );
    // the two tries ran it dry (the seek's own rewind too when it left less than the writer
    // is late), each followed by one start: the idle fill's again, then the cold start's
    let underruns = {
        let p = t.audio().pcm();
        assert!((2..=3).contains(&p.underruns), "{}", p.underruns);
        assert_eq!(
            (p.starts, p.state),
            (p.underruns + 1, FakePcmState::Running)
        );
        u64::from(p.underruns)
    };
    assert_eq!(t.p.status().counters.audio_underruns, underruns);
    t.ended(Duration::from_secs(15));
}

/// A resume whose rewind cuts a burst of the stream (the pause's took nothing back, so the
/// stream's audio is still in the PCM; the resume's comes short): the burst's rest goes out
/// before the idle fill and is counted as the stream's, so the sound and the picture go on in
/// step.
#[test]
fn a_resume_whose_rewind_cuts_a_burst_of_the_stream_stays_in_step() {
    let mut t = Test::with_audio(24 * 8, 24, kept_alive);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(1200)));
    t.audio().pcm().rewind_short = u64::MAX;
    t.p.pause();
    assert!(
        wait_until(|| t.audio().pcm().rewinds >= 1),
        "the pause's rewind"
    );
    // a third of a burst (10.7 ms) short, inside the stream's audio
    t.audio().pcm().rewind_short = 512;
    t.p.play();
    assert!(
        wait_until(|| t.audio().pcm().rewinds >= 2),
        "the resume's rewind"
    );
    let from = t.p.status().position;
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
        && s.position > from + Duration::from_millis(400)));
    let off = out_of_step(&t, AC3.0, AC3.1);
    assert!(
        off.is_some_and(|o| o.abs() <= 3_000),
        "sound against picture: {off:?} µs"
    );
    t.ended(Duration::from_secs(15));
    let pts = burst_times(&t.audio().pcm());
    assert!(pts.windows(2).all(|w| w[1] - w[0] == 32_000), "{pts:?}");
    assert_eq!(t.p.status().counters.audio_underruns, 0);
}

#[test]
fn the_device_lost_while_kept_alive_plays_on_silent() {
    let mut t = Test::with_audio(24 * 6, 24, kept_alive);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(800)));
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    let now = (t.audio().clock)();
    t.audio().pcm().fail_at_us = Some(now + 100_000);
    std::thread::sleep(Duration::from_millis(300));
    t.p.play();
    t.ended(Duration::from_secs(15));
    let st = t.p.status();
    assert!(
        st.audio.as_ref().is_some_and(|a| a.failed.is_some()),
        "{:?}",
        st.audio
    );
}

/// TrueHD (MAT on HBR) idles on pause bursts, one every four 8-channel frames (the default),
/// or on zeros, as the settings say (Idle signal for TrueHD).
#[test]
fn truehd_idles_on_zeros_or_on_pause_bursts_when_asked() {
    for fill in [IdleFill::Zeros, IdleFill::PauseBursts] {
        let s = Settings {
            audio_idle_truehd: fill,
            ..settings()
        };
        let mut t = Test::new_with(24 * 4, true, s, |b, c| {
            b.gop = 24;
            b.audio = Some(FakeAudio {
                keep_alive: true,
                can_pause: false,
                ..FakeAudio::truehd(c)
            });
        });
        t.started("film.mkv");
        assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(800)));
        t.p.pause();
        assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
        std::thread::sleep(Duration::from_millis(300));
        {
            let p = t.audio().pcm();
            // the fake's TrueHD burst: one 833 µs packet at 192 kHz; IEC 61937 type 22
            let pieces = pieces(&p, 159, 4, 22);
            let pauses = pieces
                .iter()
                .filter(|x| matches!(x, Piece::Pause { .. }))
                .count();
            assert_eq!(
                pauses > 0,
                fill == IdleFill::PauseBursts,
                "{fill:?}: {pauses}"
            );
            assert!(p.idle_written > 0);
        }
        t.p.play();
        t.ended(Duration::from_secs(15));
        assert_eq!(t.audio().pcm().resets, 0);
    }
}

// ---- a held key, and a decoder that never comes back ----

/// Chapters every 10 s.
fn chapters_every_10s(n: u64) -> Vec<Chapter> {
    (0..n)
        .map(|i| Chapter {
            start: Duration::from_secs(i * 10),
            title: String::new(),
        })
        .collect()
}

/// Paused at 5 s (a seek there), past the seek spacing: the chapter steps then count from
/// 0 s, the start of the chapter 5 s is in.
fn from_5s(t: &mut Test) -> u64 {
    t.p.seek(5.0, false);
    let ev = events_until(&t.rx, &PlayerEvent::Seeked, Duration::from_secs(10));
    assert_eq!(ev.last(), Some(&PlayerEvent::Seeked), "{ev:?}");
    assert!(
        wait_for(&t.p, |s| near(s.position, 5)),
        "{:?}",
        t.p.status().position
    );
    std::thread::sleep(Duration::from_millis(600));
    0
}

/// How many of `events` are `e`.
fn count(events: &[PlayerEvent], e: &PlayerEvent) -> usize {
    events.iter().filter(|x| *x == e).count()
}

/// Up held down: its repeats come faster than seeks finish. They fold into few seeks (the
/// Pi's decoder ran out of memory after 11 in 2 s), to where the last one aims, each
/// answered; a stop right after is taken at once.
#[test]
fn a_held_key_folds_its_steps_into_few_seeks_to_the_last_target() {
    let mut t = Test::new(24 * 600, false, |b, _| b.chapters = chapters_every_10s(60));
    t.started("chapters.mkv");
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    // a known place to step from (the virtual clock may run on before the pause takes)
    let from = from_5s(&mut t);
    let decoders = t.backend.decoders.load(Ordering::Relaxed);
    for _ in 0..12 {
        t.p.chapter(ChapterStep::Next);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        wait_for(&t.p, |s| near(s.position, from + 120)),
        "twelve chapters on from {from} s: {:?}",
        t.p.status().position
    );
    let seeks = t.backend.decoders.load(Ordering::Relaxed) - decoders;
    assert!((1..=3).contains(&seeks), "{seeks} seeks for 12 steps");
    let t0 = Instant::now();
    t.p.stop();
    let ev = events_until(&t.rx, &PlayerEvent::Stopped, Duration::from_secs(5));
    assert!(t0.elapsed() < Duration::from_secs(2), "{:?}", t0.elapsed());
    assert_eq!(count(&ev, &PlayerEvent::Seeking), 12, "{ev:?}");
    assert_eq!(count(&ev, &PlayerEvent::Seeked), 12, "{ev:?}");
    assert_eq!(ev.last(), Some(&PlayerEvent::Stopped));
    back_in_the_ui_mode(&t.display);
}

/// Seeks a while apart are each carried out, one after the other.
#[test]
fn seeks_apart_are_each_carried_out() {
    let mut t = Test::new(24 * 600, false, |b, _| b.chapters = chapters_every_10s(60));
    t.started("chapters.mkv");
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    let from = from_5s(&mut t);
    let decoders = t.backend.decoders.load(Ordering::Relaxed);
    for want in [10, 20, 30] {
        t.p.chapter(ChapterStep::Next);
        assert!(
            wait_for(&t.p, |s| near(s.position, from + want)),
            "{want} s on from {from} s: {:?}",
            t.p.status().position
        );
        std::thread::sleep(Duration::from_millis(600));
    }
    assert_eq!(t.backend.decoders.load(Ordering::Relaxed) - decoders, 3);
}

/// A decoder stuck inside FFmpeg (the Pi's, after CMA ran out) at a seek: a stop is taken
/// at once, the stuck thread is left behind after a bounded wait, the screen comes back, and
/// the next file plays.
#[test]
fn a_stop_during_a_stuck_seek_restores_the_screen_and_the_next_file_plays() {
    let hang = Arc::new(FakeHang::new(2));
    let h = hang.clone();
    let mut t = Test::new(24 * 600, false, move |b, _| b.hang = Some(h));
    t.started("film.mkv");
    t.p.seek(30.0, false);
    assert!(wait_until(|| hang.entered.load(Ordering::SeqCst)));
    let t0 = Instant::now();
    t.p.stop();
    let ev = events_until(&t.rx, &PlayerEvent::Stopped, Duration::from_secs(8));
    assert_eq!(ev.last(), Some(&PlayerEvent::Stopped), "{ev:?}");
    assert!(
        t0.elapsed() < Duration::from_secs(5),
        "stopped after {:?}",
        t0.elapsed()
    );
    assert!(!ev.contains(&PlayerEvent::Seeked), "{ev:?}");
    // the core hears of the stuck thread before the stop's end
    let n = ev.len();
    assert_eq!(ev[n - 2], PlayerEvent::LeftBehind, "{ev:?}");
    back_in_the_ui_mode(&t.display);
    t.started("next.mkv");
    t.p.stop();
    let ev = events_until(&t.rx, &PlayerEvent::Stopped, Duration::from_secs(5));
    assert_eq!(ev.last(), Some(&PlayerEvent::Stopped), "{ev:?}");
    hang.release();
}

/// The same stuck seek left alone fails the file as stalled, saying a thread was left
/// behind; the screen comes back and the next file plays.
#[test]
fn a_stuck_seek_fails_the_file_typed_and_the_next_file_plays() {
    let hang = Arc::new(FakeHang::new(2));
    let h = hang.clone();
    let mut t = Test::new(24 * 600, false, move |b, _| b.hang = Some(h));
    t.started("film.mkv");
    t.p.seek(30.0, false);
    let ev = events_until(&t.rx, &PlayerEvent::Ended, Duration::from_secs(15));
    match ev.last() {
        Some(PlayerEvent::Failed(f)) => {
            // typed, for the core to restart the program; the text says what came first
            assert_eq!(f.kind, tern_core::status::FailureKind::LeftBehind, "{f:?}");
            assert!(f.text.contains("no frame within"), "{}", f.text);
            assert!(f.text.contains("left behind"), "{}", f.text);
            let n = ev.len();
            assert_eq!(ev[n - 2], PlayerEvent::LeftBehind, "{ev:?}");
        }
        other => panic!("{other:?} in {ev:?}"),
    }
    back_in_the_ui_mode(&t.display);
    t.started("next.mkv");
    t.p.stop();
    let ev = events_until(&t.rx, &PlayerEvent::Stopped, Duration::from_secs(5));
    assert_eq!(ev.last(), Some(&PlayerEvent::Stopped), "{ev:?}");
    hang.release();
}

/// A seek stuck in the decoder with a held key's repeats queued behind it: a stop is still
/// seen at once, and answered after the teardown's 3 s.
#[test]
fn a_stop_behind_a_held_key_during_a_stuck_seek_is_seen_at_once() {
    let hang = Arc::new(FakeHang::new(2));
    let h = hang.clone();
    let mut t = Test::new(24 * 600, false, move |b, _| {
        b.chapters = chapters_every_10s(60);
        b.hang = Some(h);
    });
    t.started("film.mkv");
    t.p.seek(30.0, false);
    assert!(wait_until(|| hang.entered.load(Ordering::SeqCst)));
    for _ in 0..20 {
        t.p.chapter(ChapterStep::Next);
        std::thread::sleep(Duration::from_millis(10));
    }
    let t0 = Instant::now();
    t.p.stop();
    let ev = events_until(&t.rx, &PlayerEvent::Stopped, Duration::from_secs(15));
    assert_eq!(ev.last(), Some(&PlayerEvent::Stopped), "{ev:?}");
    assert!(
        t0.elapsed() < Duration::from_secs(5),
        "stopped after {:?}",
        t0.elapsed()
    );
    assert!(ev.contains(&PlayerEvent::LeftBehind), "{ev:?}");
    hang.release();
}

/// A demuxer late in a slow read at a stop: left behind after 3 s like a stuck decoder, but
/// it holds no device (only the read-only file), so no `LeftBehind` (no restart); the next
/// file plays, and the demuxer ends by itself once its read returns.
#[test]
fn a_demuxer_late_in_a_read_is_left_without_a_restart() {
    let hang = Arc::new(FakeHang::new(150));
    let h = hang.clone();
    let mut t = Test::new(24 * 600, false, move |b, _| b.demux_hang = Some(h));
    t.started("film.mkv");
    assert!(wait_until(|| hang.entered.load(Ordering::SeqCst)));
    t.p.stop();
    let ev = events_until(&t.rx, &PlayerEvent::Stopped, Duration::from_secs(8));
    assert_eq!(ev.last(), Some(&PlayerEvent::Stopped), "{ev:?}");
    assert!(!ev.contains(&PlayerEvent::LeftBehind), "{ev:?}");
    back_in_the_ui_mode(&t.display);
    hang.release();
    t.started("next.mkv");
    t.p.stop();
    let ev = events_until(&t.rx, &PlayerEvent::Stopped, Duration::from_secs(5));
    assert_eq!(ev.last(), Some(&PlayerEvent::Stopped), "{ev:?}");
}

/// A decoder whose close is stuck at a seek is left behind; when it comes back later, while
/// the next file plays, its thread does nothing more: no decoder opened, the next file's
/// status and picture untouched.
#[test]
fn a_decode_thread_that_comes_back_late_leaves_the_next_file_alone() {
    let hang = Arc::new(FakeHang::at_close(1));
    let h = hang.clone();
    let mut t = Test::new(24 * 600, false, move |b, _| b.hang = Some(h));
    t.started("film.mkv");
    t.p.seek(30.0, false);
    assert!(wait_until(|| hang.entered.load(Ordering::SeqCst)));
    t.p.stop();
    let ev = events_until(&t.rx, &PlayerEvent::Stopped, Duration::from_secs(8));
    assert_eq!(ev.last(), Some(&PlayerEvent::Stopped), "{ev:?}");
    assert!(ev.contains(&PlayerEvent::LeftBehind), "{ev:?}");
    t.started("next.mkv");
    // paused, so the virtual clock doesn't play it out meanwhile
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    let opened = t.backend.decoders.load(Ordering::Relaxed);
    let decoding = t.p.status().video.map(|v| v.decoding);
    hang.release();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        t.backend.decoders.load(Ordering::Relaxed),
        opened,
        "no decoder opened"
    );
    assert_eq!(t.p.status().video.map(|v| v.decoding), decoding);
    assert_eq!(t.p.status().state, PlayerState::Paused);
    t.p.stop();
    let ev = events_until(&t.rx, &PlayerEvent::Stopped, Duration::from_secs(5));
    assert_eq!(ev.last(), Some(&PlayerEvent::Stopped), "{ev:?}");
}

/// TrueHD kept alive (MAT bursts of 20 ms, 3840 frames at 192 kHz) through a run of quick
/// seeks (a held chapter key), a pause and a resume: every byte on the wire is a whole MAT
/// burst, of the stream or of the idle fill, or zeros (on pause bursts), the stream's bursts
/// run on in order but where a seek jumped, and the PCM is never dropped. Under each TrueHD
/// idle fill.
#[test]
fn truehd_kept_alive_through_quick_seeks_keeps_every_mat_burst_whole() {
    const MAT: (u64, u16) = (3840, 22);
    for fill in MAT_FILLS {
        let mut t = on_fill(fill, 24 * 40, mat_kept_alive);
        t.started("film.mkv");
        assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(800)));
        let decoders = t.backend.decoders.load(Ordering::Relaxed);
        for _ in 0..6 {
            t.p.seek(2.0, true);
            std::thread::sleep(Duration::from_millis(40));
        }
        assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
            && s.position > Duration::from_secs(13)));
        let seeks = t.backend.decoders.load(Ordering::Relaxed) - decoders;
        assert!((1..=3).contains(&seeks), "{fill:?}: {seeks} seeks for 6");
        std::thread::sleep(Duration::from_millis(400));
        t.p.pause();
        assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
        std::thread::sleep(Duration::from_millis(300));
        t.p.play();
        assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing));
        std::thread::sleep(Duration::from_millis(600));
        let off = match fill {
            IdleFill::EmptyMat => mat_out_of_step(&t),
            IdleFill::PauseBursts | IdleFill::Zeros => out_of_step(&t, MAT.0, MAT.1),
        };
        assert!(
            off.is_some_and(|o| o.abs() <= 3_000),
            "{fill:?}: sound against picture: {off:?} µs"
        );
        t.p.stop();
        let ev = events_until(&t.rx, &PlayerEvent::Stopped, Duration::from_secs(5));
        assert_eq!(ev.last(), Some(&PlayerEvent::Stopped), "{ev:?}");
        let p = t.audio().pcm();
        assert_eq!((p.starts, p.resets), (1, 0), "{fill:?}: never dropped");
        // whole bursts (or zeros on pause bursts: the reader fails on anything else); the
        // stream in order between the jumps the seeks made
        let pieces = mat_wire(&p, fill);
        let mut jumps = 0;
        let mut last: Option<i64> = None;
        for x in &pieces {
            if let Piece::Burst { pts, .. } = x {
                if last.is_some_and(|l| pts - l != 20_000) {
                    jumps += 1;
                }
                last = Some(*pts);
            }
        }
        assert!(
            jumps as u32 <= seeks,
            "{fill:?}: {jumps} jumps for {seeks} seeks"
        );
        // and idle fill between them: pause bursts or empty MAT frames
        assert!(
            pieces.iter().any(|x| matches!(x, Piece::Pause { .. })),
            "{fill:?}"
        );
    }
}

// ---- HBR: rewinds in whole runs of 64 frames ----

/// TrueHD as the Pi sends it: MAT bursts of 20 ms (3840 frames at 192 kHz x 8), kept alive.
fn mat_kept_alive(c: Clock) -> FakeAudio {
    FakeAudio {
        keep_alive: true,
        can_pause: false,
        packet_us: 20_000,
        ..FakeAudio::truehd(c)
    }
}

/// The wire the fake's packer made of `stream`, byte for byte (TrueHD: data type 22).
fn wire_of(stream: &[Chunk], frames_per_packet: usize, fb: usize) -> Vec<u8> {
    let mut w = Vec::new();
    for c in stream {
        match *c {
            Chunk::Silence(n) => w.resize(w.len() + n as usize * fb, 0),
            Chunk::Packet(pts) => {
                let start = w.len();
                w.resize(start + frames_per_packet * fb, 0);
                let b = &mut w[start..];
                for (i, v) in [0xf872u16, 0x4e1f, 22, 64].iter().enumerate() {
                    b[2 * i..2 * i + 2].copy_from_slice(&v.to_le_bytes());
                }
                b[8..16].copy_from_slice(&pts.to_le_bytes());
            }
        }
    }
    w
}

/// Pauses, resumes and seeks on HBR: every rewind takes back a multiple of 64 frames
/// (alsa-lib's iec958 plugin keeps its channel-status block in place only then), still
/// leaves at least the 10 ms it keeps, and the MAT stream stays whole and in step; also when
/// the PCM takes back less than asked.
#[test]
fn hbr_rewinds_take_whole_runs_of_64_frames_and_keep_10_ms() {
    for short in [0, 5] {
        let mut t = Test::with_audio(24 * 30, 24, mat_kept_alive);
        t.audio().pcm().rewind_short = short;
        t.started("film.mkv");
        assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(800)));
        for _ in 0..2 {
            t.p.pause();
            assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
            std::thread::sleep(Duration::from_millis(150));
            t.p.play();
            assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing));
            std::thread::sleep(Duration::from_millis(300));
        }
        t.p.seek(2.0, true);
        std::thread::sleep(Duration::from_millis(600));
        t.p.seek(-1.0, true);
        std::thread::sleep(Duration::from_millis(700));
        let off = out_of_step(&t, 3840, 22);
        assert!(
            off.is_some_and(|o| o.abs() <= 3_000),
            "short {short}: sound against picture: {off:?} µs"
        );
        t.p.stop();
        let ev = events_until(&t.rx, &PlayerEvent::Stopped, Duration::from_secs(5));
        assert_eq!(ev.last(), Some(&PlayerEvent::Stopped), "{ev:?}");
        let p = t.audio().pcm();
        let taken: Vec<&(u64, u64)> = p.rewind_log.iter().filter(|(n, _)| *n > 0).collect();
        assert!(taken.len() >= 3, "short {short}: {:?}", p.rewind_log);
        // 10 ms at 192 kHz
        for &&(n, left) in &taken {
            assert_eq!(n % 64, 0, "short {short}: {:?}", p.rewind_log);
            assert!(left >= 1920, "short {short}: {:?}", p.rewind_log);
        }
        // whole bursts and zeros only
        let _ = pieces(&p, 3840, 4, 22);
        assert_eq!((p.starts, p.resets), (1, 0), "never dropped");
    }
}

/// Plain play on HBR: what goes on the wire is what the packer made, byte for byte (the
/// writes in runs of 64 frames change only how it is cut), with no idle fill and no rewind.
#[test]
fn hbr_plain_play_is_byte_exact() {
    let mut t = Test::with_audio(24 * 4, 24, mat_kept_alive);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(1500)));
    let p = t.audio().pcm();
    assert_eq!((p.rewinds, p.idle_written), (0, 0));
    let want = wire_of(&p.stream, 3840, p.frame_bytes);
    assert!(p.wire.len() > 3840 * 16 * 20, "{}", p.wire.len());
    assert!(
        want.len() >= p.wire.len() && want[..p.wire.len()] == p.wire[..],
        "the wire differs from what was packed"
    );
    // each write ended on a 64-frame run, or at a unit's end
    assert_eq!(p.wire.len() % (64 * 16), 0);
}

// ---- a seek's hand-over on a busy box ----

/// TrueHD (MAT on HBR) kept alive whose packer refuses the first 6 packets after each start
/// (before a major sync): each seek's audio starts 120 ms after its picture, the lead-in
/// zeros written ahead of the first burst, as on the Pi (100 to 200 ms there).
fn mat_refusing(c: Clock) -> FakeAudio {
    FakeAudio {
        refuse_first: 6,
        ..mat_kept_alive(c)
    }
}

/// TrueHD's idle fills, for the tests that run under each: pause bursts and empty MAT frames.
const MAT_FILLS: [IdleFill; 2] = [IdleFill::PauseBursts, IdleFill::EmptyMat];

/// A TrueHD test idling on `fill`.
fn on_fill(fill: IdleFill, frames: u32, make: impl FnOnce(Clock) -> FakeAudio) -> Test {
    let s = Settings {
        audio_idle_truehd: fill,
        ..settings()
    };
    with_settings(s, frames, make)
}

/// The MAT wire as bursts of the stream and idle fill, read by the reader that knows `fill`:
/// an empty MAT frame is a burst of TrueHD's own data type, which the pause-burst reader
/// would take for one of the stream's.
fn mat_wire(p: &FakePcm, fill: IdleFill) -> Vec<Piece> {
    match fill {
        IdleFill::EmptyMat => mat_pieces(&p.wire, p.frame_bytes),
        IdleFill::PauseBursts | IdleFill::Zeros => pieces(p, 3840, 4, 22),
    }
}

/// Seeks to `secs` and waits until the new position plays 600 ms in; then the sound and the
/// picture are in step (the wire read as `fill` makes it).
fn seek_and_check(t: &mut Test, secs: f64, fill: IdleFill, what: &str) {
    t.p.seek(secs, false);
    let past = Duration::from_secs_f64(secs + 0.6);
    assert!(
        wait_for(&t.p, |s| s.state == PlayerState::Playing
            && s.position > past),
        "{what}: the seek to {secs} s plays"
    );
    let off = match fill {
        IdleFill::EmptyMat => mat_out_of_step(t),
        IdleFill::PauseBursts | IdleFill::Zeros => out_of_step(t, 3840, 22),
    };
    assert!(
        off.is_some_and(|o| o.abs() <= 3_000),
        "{what}: after the seek to {secs} s, sound against picture: {off:?} µs"
    );
}

/// The audio thread held up at each seek as long as the Pi's journal shows it (2026-12-14:
/// 10 ms queued after a seek's rewind ran the PCM dry at 5 of 91 seeks, and its hand-overs
/// came 11 to 65 ms after the seeks' ends for about 6 ms of work), here 30 ms: after every
/// rewind (the writer late), or in the stream's first write after the idle fill (alsa-lib
/// converting it while the thread is preempted). A seek keeps 40 ms queued, so the PCM
/// never runs dry and is never dropped, and each new position's picture and sound start
/// together without a frame dropped. Under each TrueHD idle fill.
#[test]
fn seeks_kept_alive_ride_out_a_writer_held_up_for_30_ms() {
    for (fill, (late, stall)) in MAT_FILLS
        .into_iter()
        .flat_map(|f| [(f, (30_000, 0)), (f, (0, 30_000))])
    {
        let what =
            format!("{fill:?}: late after a rewind {late} µs, in the hand-over's write {stall} µs");
        let mut t = on_fill(fill, 24 * 40, mat_refusing);
        t.started("film.mkv");
        assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(800)));
        {
            let mut p = t.audio().pcm();
            p.late_after_rewind_us = late;
            (p.handover_write_us, p.handover_stalls) = (stall, u32::MAX);
        }
        for secs in [4.0, 9.0, 14.0, 19.0] {
            seek_and_check(&mut t, secs, fill, &what);
        }
        let c = t.p.status().counters;
        assert!(
            (c.dropped == 0 && c.repeated == 0) || c.late > 0,
            "{what}: {c:?}"
        );
        t.p.stop();
        let ev = events_until(&t.rx, &PlayerEvent::Stopped, Duration::from_secs(5));
        assert_eq!(ev.last(), Some(&PlayerEvent::Stopped), "{ev:?}");
        let p = t.audio().pcm();
        assert_eq!(
            (p.underruns, p.starts, p.resets),
            (0, 1, 0),
            "{what}: never ran dry, never dropped"
        );
        // whole bursts of the stream and of the idle fill (and zeros, on pause bursts) only
        let _ = mat_wire(&p, fill);
    }
}

/// The thread held up 100 ms once it has written a seek's new audio behind the idle fill,
/// longer than the idle ahead of it: the clock was published only after that, and the
/// presenter decided the vblank the new audio's first frame played at without it, so the
/// frame due one vblank later was dropped as late (one at most seeks to a key frame on the
/// Pi). Published before the stream's audio is written, the clock is there in time. Under
/// each TrueHD idle fill.
#[test]
fn a_seeks_clock_goes_out_before_its_audio_so_no_frame_is_dropped() {
    for fill in MAT_FILLS {
        let mut t = on_fill(fill, 24 * 40, mat_refusing);
        t.started("film.mkv");
        assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(800)));
        t.audio().pcm().handover_status_us = 100_000;
        let what = format!("{fill:?}: held up after the hand-over's writes");
        for secs in [4.0, 9.0, 14.0] {
            seek_and_check(&mut t, secs, fill, &what);
        }
        let c = t.p.status().counters;
        assert!(
            (c.dropped == 0 && c.repeated == 0) || c.late > 0,
            "{what}: {c:?}"
        );
        t.p.stop();
        let ev = events_until(&t.rx, &PlayerEvent::Stopped, Duration::from_secs(5));
        assert_eq!(ev.last(), Some(&PlayerEvent::Stopped), "{ev:?}");
        let p = t.audio().pcm();
        assert_eq!((p.underruns, p.starts, p.resets), (0, 1, 0), "{what}");
        let _ = mat_wire(&p, fill);
    }
}

/// One hand-over held up longer than the idle ahead of it (100 ms): the PCM runs dry while
/// the stream's first write is converted, and takes that write after it stopped, so it never
/// plays. The clock published for it stands again, the idle fill starts again, and the next
/// try goes on: the sound skips that one write (at most `outbox::WRITE_MAX_US` or one whole
/// burst) with the clock, and the picture neither drops a frame nor, ahead of a clock that
/// ran on without sound, repeats one. On the Pi the write was a buffer's worth (up to 150 ms)
/// and the picture then dropped three frames and one more 15 frames later. The wire is whole
/// bursts throughout: the write lost is never half of one (with the 10 ms cap alone a MAT
/// burst went out in two writes, and on empty MAT frames the half after the lost one went
/// out without its preamble). Under each TrueHD idle fill.
#[test]
fn an_underrun_at_a_seeks_hand_over_costs_one_write_and_no_frame() {
    for fill in MAT_FILLS {
        let mut t = on_fill(fill, 24 * 40, mat_refusing);
        t.started("film.mkv");
        assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(800)));
        {
            let mut p = t.audio().pcm();
            (p.handover_write_us, p.handover_stalls) = (100_000, 1);
        }
        let what = format!("{fill:?}: one hand-over held up 100 ms");
        seek_and_check(&mut t, 4.0, fill, &what);
        // past where the smoothing corrects an error (15 frames)
        assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(5400)));
        let c = t.p.status().counters;
        assert!(
            (c.dropped == 0 && c.repeated == 0) || c.late > 0,
            "{what}: {c:?}"
        );
        assert_eq!(c.audio_underruns, 1, "{what}: {c:?}");
        t.p.stop();
        let ev = events_until(&t.rx, &PlayerEvent::Stopped, Duration::from_secs(5));
        assert_eq!(ev.last(), Some(&PlayerEvent::Stopped), "{ev:?}");
        let p = t.audio().pcm();
        assert_eq!(p.handover_stalls, 0, "{what}: the stall came");
        assert_eq!(
            (p.underruns, p.recovers, p.starts, p.resets),
            (1, 1, 2, 0),
            "{what}: recovered once and fed again, never dropped"
        );
        let _ = mat_wire(&p, fill);
    }
}

// ---- out of frame memory (CMA full): hold back, then a new decoder ----

/// A few packets the decoder has no frame memory for (FFmpeg's `ENOMEM`, fixed to come back
/// rather than hang): the file plays on with the same decoder, the pictures from the error
/// to the next key frame held back (they'd be damaged), the rest shown.
#[test]
fn an_out_of_memory_burst_holds_pictures_back_until_the_next_key_frame() {
    let up = up_log();
    let u = up.clone();
    let mut t = Test::new(24 * 4, false, move |b, _| {
        b.gop = 24;
        b.nomem_frames = vec![30, 31, 32];
        b.frames_up = Some(u);
    });
    t.p.open(Path::new("film.mkv"));
    t.ended(Duration::from_secs(20));
    let shown = frames_up(&up);
    assert!(
        !shown.iter().any(|n| (30..48).contains(n)),
        "damaged pictures went up: {shown:?}"
    );
    assert!(shown.iter().any(|n| *n < 30) && shown.iter().any(|n| *n >= 48));
    assert_eq!(t.backend.decoders.load(Ordering::Relaxed), 1, "no reopen");
    back_in_the_ui_mode(&t.display);
}

/// The decoder without frame memory for good: after 8 errors in a row a new one, from the
/// next key frame; when that has none either, the file fails, typed (the decoder, ENOMEM),
/// with the screen back.
#[test]
fn out_of_memory_for_good_reopens_once_then_fails_typed() {
    let mut t = Test::new(24 * 6, false, |b, _| {
        b.gop = 24;
        b.nomem_from = Some(30);
    });
    t.p.open(Path::new("film.mkv"));
    let ev = events_until(&t.rx, &PlayerEvent::Ended, Duration::from_secs(20));
    match ev.last() {
        Some(PlayerEvent::Failed(f)) => {
            assert_eq!(
                (f.kind, f.errno),
                (tern_core::status::FailureKind::Decoder, Some(12)),
                "{f:?}"
            );
        }
        other => panic!("{other:?} in {ev:?}"),
    }
    assert_eq!(t.backend.decoders.load(Ordering::Relaxed), 2, "one reopen");
    back_in_the_ui_mode(&t.display);
    // the player takes the next file
    t.started("next.mkv");
}

/// The decoder full when its stored out-of-memory error comes out of receive: the packet it
/// didn't take (here the key frame that ends the hold) goes in again, so the pictures come
/// back at that key frame, not a GOP later.
#[test]
fn an_out_of_memory_error_while_full_sends_the_packet_again() {
    let up = up_log();
    let u = up.clone();
    let mut t = Test::new(24 * 4, false, move |b, _| {
        b.gop = 24;
        b.nomem_when_full = Some(48);
        b.frames_up = Some(u);
    });
    t.p.open(Path::new("film.mkv"));
    t.ended(Duration::from_secs(20));
    let shown = frames_up(&up);
    assert!(
        shown.iter().any(|n| (48..72).contains(n)),
        "the key frame was lost: {shown:?}"
    );
    assert_eq!(t.backend.decoders.load(Ordering::Relaxed), 1);
}

// ---- the idle fills: low-level noise for decoded audio, empty MAT frames for TrueHD ----

/// A test whose audio is `make`'s, under settings `s`, at 24 frames a GOP.
fn with_settings(s: Settings, frames: u32, make: impl FnOnce(Clock) -> FakeAudio) -> Test {
    Test::new_with(frames, true, s, |b, c| {
        b.gop = 24;
        b.audio = Some(make(c));
    })
}

/// The wire of a TrueHD sink whose idle fill is empty MAT frames, cut into whole MAT
/// bursts: each the fake's burst of a packet (`Piece::Burst`) or an empty MAT frame
/// (`Piece::Pause`), byte for byte; anything else (zeros, a pause burst, a burst cut short)
/// fails the test. A wire read while it is written may end inside its last burst.
fn mat_pieces(wire: &[u8], fb: usize) -> Vec<Piece> {
    let mut empty = Vec::new();
    iec61937::empty_mat_burst(&mut empty);
    let (n, fb) = (empty.len(), fb.max(1));
    let mut out = Vec::new();
    for (k, b) in wire.chunks(n).enumerate() {
        let at = (k * n / fb) as u64;
        if b == &empty[..b.len()] {
            out.push(Piece::Pause { at });
            continue;
        }
        let Some(pts) = b
            .get(8..16)
            .map(|x| i64::from_le_bytes(x.try_into().unwrap_or_default()))
        else {
            panic!("a burst's head that is neither at frame {at}: {b:02x?}");
        };
        let want = wire_of(&[Chunk::Packet(pts)], 3840, fb);
        assert!(
            b == &want[..b.len()],
            "neither an empty MAT frame nor a whole burst of the stream at frame {at} ({} bytes)",
            b.len()
        );
        out.push(Piece::Burst { at, pts });
    }
    out
}

/// [`out_of_step`] on a wire of MAT bursts and empty MAT frames.
fn mat_out_of_step(t: &Test) -> Option<i64> {
    let st = t.p.status();
    let now = (t.audio().clock)();
    // the wire copied out first: the audio thread waits on the fake's lock while it is held
    let (played, rate, wire, fb) = {
        let mut p = t.audio().pcm();
        (
            p.played_at(now),
            u64::from(p.rate),
            p.wire.clone(),
            p.frame_bytes,
        )
    };
    let heard = media_at(&mat_pieces(&wire, fb), played, 3840, rate)?;
    let at = st.position_at?.as_micros() as i64;
    let seen = st.position.as_micros() as i64 + (now - at);
    Some(heard - seen)
}

fn mat_refusing_on_empty_frames() -> Settings {
    Settings {
        audio_idle_truehd: IdleFill::EmptyMat,
        ..settings()
    }
}

/// Kept alive, the idle fill brings the PCM back to two periods at least, in whole units:
/// on the Pi's HBR PCM (periods of 7680 frames) a burst of empty MAT frames (3840) is written
/// as soon as the level is under 80 ms, not only once it is under 60 ms (the fake under load:
/// 21 ms left at one look, which wrote nothing, and the next came 39 ms later, after the PCM
/// ran dry); runs of 64 frames and single frames (decoded audio) as before.
#[test]
fn idle_fill_tops_up_to_two_periods_in_whole_units() {
    use crate::player::idle_top_up;
    let want = 2 * 7680;
    for (queued, unit, top_up) in [
        (want, 3840, 0),
        (want + 1, 3840, 0),
        (want - 1, 3840, 3840),
        (want - 3840, 3840, 3840),
        (want - 3841, 3840, 7680),
        (4005, 3840, 11_520),
        (0, 3840, want),
        (want - 1, 64, 64),
        (want - 100, 64, 128),
        (want - 100, 1, 100),
        (want - 100, 0, 100),
    ] {
        let n = idle_top_up(queued, want, unit);
        assert_eq!(n, top_up, "{queued} queued, units of {unit}");
        assert!(n == 0 || queued + n >= want);
    }
}

/// TrueHD kept alive on empty MAT frames through a pause and a seek: every byte on the wire
/// is part of a whole MAT burst, the stream's or an empty one (the lead-ins too: whole empty
/// frames), each switch on a burst's boundary; every rewind takes whole runs of 64 frames;
/// each of the stream's bursts goes out once, in order, apart from the seek's jump; the
/// sound and the picture are in step after each; the PCM is never dropped.
#[test]
fn truehd_kept_alive_on_empty_mat_frames_keeps_whole_mat_bursts() {
    let mut t = with_settings(mat_refusing_on_empty_frames(), 24 * 30, mat_refusing);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(800)));
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    std::thread::sleep(Duration::from_millis(200));
    t.p.play();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
        && s.position > Duration::from_millis(1400)));
    let off = mat_out_of_step(&t);
    assert!(
        off.is_some_and(|o| o.abs() <= 3_000),
        "after the resume: {off:?} µs"
    );
    t.p.seek(4.0, false);
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
        && s.position > Duration::from_millis(4600)));
    let off = mat_out_of_step(&t);
    assert!(
        off.is_some_and(|o| o.abs() <= 3_000),
        "after the seek: {off:?} µs"
    );
    t.p.stop();
    let ev = events_until(&t.rx, &PlayerEvent::Stopped, Duration::from_secs(5));
    assert_eq!(ev.last(), Some(&PlayerEvent::Stopped), "{ev:?}");
    let p = t.audio().pcm();
    let pieces = mat_pieces(&p.wire, p.frame_bytes);
    let empty = pieces
        .iter()
        .filter(|x| matches!(x, Piece::Pause { .. }))
        .count();
    // the lead-in (120 ms) twice, the pause (200 ms), the seek
    assert!(empty >= 20, "{empty} empty MAT frames");
    let pts: Vec<i64> = pieces
        .iter()
        .filter_map(|x| match x {
            Piece::Burst { pts, .. } => Some(*pts),
            _ => None,
        })
        .collect();
    let jumps: Vec<(i64, i64)> = pts
        .windows(2)
        .filter(|w| w[1] - w[0] != 20_000)
        .map(|w| (w[0], w[1]))
        .collect();
    assert_eq!(jumps.len(), 1, "one jump, the seek's: {jumps:?}");
    assert!(jumps[0].1 >= 4_000_000, "{jumps:?}");
    let taken: Vec<&(u64, u64)> = p.rewind_log.iter().filter(|(n, _)| *n > 0).collect();
    assert!(taken.len() >= 2, "{:?}", p.rewind_log);
    assert!(taken.iter().all(|(n, _)| n % 64 == 0), "{:?}", p.rewind_log);
    assert_eq!((p.starts, p.resets, p.underruns), (1, 0, 0));
}

/// Plain play of TrueHD with empty MAT frames as its idle fill: the wire is what the packer
/// made, byte for byte, with no idle fill and no rewind.
#[test]
fn truehd_plain_play_with_empty_mat_idle_is_byte_exact() {
    let mut t = with_settings(mat_refusing_on_empty_frames(), 24 * 4, mat_kept_alive);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(1500)));
    let p = t.audio().pcm();
    assert_eq!((p.rewinds, p.idle_written), (0, 0));
    let want = wire_of(&p.stream, 3840, p.frame_bytes);
    assert!(p.wire.len() > 3840 * 16 * 20, "{}", p.wire.len());
    assert!(
        want.len() >= p.wire.len() && want[..p.wire.len()] == p.wire[..],
        "the wire differs from what was packed"
    );
}

/// A lead-in on empty MAT frames is whole frames, rounded up: the clock's base takes the
/// difference, so the sound is in step from the stream's first burst.
#[test]
fn a_truehd_lead_in_on_empty_mat_frames_is_whole_frames() {
    let mut t = with_settings(mat_refusing_on_empty_frames(), 24 * 4, mat_refusing);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(1000)));
    let off = mat_out_of_step(&t);
    assert!(off.is_some_and(|o| o.abs() <= 3_000), "{off:?} µs");
    let p = t.audio().pcm();
    // 120 ms asked: 23,040 frames, six whole frames
    assert_eq!(p.lead_ins, [23_040]);
    let pieces = mat_pieces(&p.wire, p.frame_bytes);
    assert!(
        pieces[..6].iter().all(|x| matches!(x, Piece::Pause { .. })),
        "{:?}",
        &pieces[..7]
    );
    assert!(
        matches!(pieces[6], Piece::Burst { .. }),
        "{:?}",
        &pieces[..7]
    );
}

fn decoded_kept_alive(c: Clock) -> FakeAudio {
    FakeAudio {
        keep_alive: true,
        can_pause: false,
        ..FakeAudio::aac(c)
    }
}

/// What the fake PCM put on the wire, copied out of its lock (the audio thread waits on the
/// lock while a test holds it), with what it counted.
struct Wire {
    wire: Vec<u8>,
    packed: Vec<i64>,
    frame_bytes: usize,
    idle_written: u64,
    counts: (u32, u32, u32),
}

impl Wire {
    fn of(t: &Test) -> Wire {
        let p = t.audio().pcm();
        Wire {
            wire: p.wire.clone(),
            packed: p.packed.clone(),
            frame_bytes: p.frame_bytes,
            idle_written: p.idle_written,
            counts: (p.starts, p.resets, p.underruns),
        }
    }
}

/// The wire of decoded audio, frame by frame: the stream's frames as packed, in order (a
/// packet the PCM never took, dropped at a seek, skipped), and noise between them, each run
/// a stretch of the sink's generator (seeded [`NOISE_SEED`]) further on than the last.
/// Returns the noise's samples; fails on any frame that is neither.
fn noise_and_stream(wire: &Wire, frames_per_packet: usize) -> (Vec<i32>, usize) {
    let fb = wire.frame_bytes;
    let ch = fb / 4;
    let mut want: Vec<u8> = Vec::new();
    let mut starts = Vec::new();
    for pts in &wire.packed {
        let start = want.len();
        starts.push((start, *pts));
        want.resize(start + frames_per_packet * fb, 0);
        want[start..start + 8].copy_from_slice(&pts.to_le_bytes());
    }
    let mut g = IdleNoise::new(NOISE_SEED, NoiseFormat::S32);
    let noise_ahead: Vec<i32> = (0..48_000 * ch * 20).map(|_| g.sample()).collect();
    let (mut s, mut at, mut noise) = (0usize, 0usize, Vec::new());
    for (k, f) in wire.wire.chunks_exact(fb).enumerate() {
        if want.get(s..s + fb) == Some(f) {
            s += fb;
            continue;
        }
        let first = i64::from_le_bytes(f[..8].try_into().unwrap_or_default());
        if let Some(&(start, _)) = starts.iter().find(|(o, pts)| *o > s && *pts == first) {
            // the packets before it were dropped (a seek)
            s = start + fb;
            continue;
        }
        let smp: Vec<i32> = f
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| i32::from_le_bytes(*b))
            .collect();
        if noise_ahead.get(at..at + ch) != Some(&smp[..]) {
            // a new run (what a rewind took back of the last is gone): further on
            let next = (at..noise_ahead.len().saturating_sub(ch))
                .step_by(ch)
                .find(|&j| noise_ahead[j..j + ch] == smp[..]);
            at = next.unwrap_or_else(|| {
                panic!("frame {k}: neither the stream's nor the sink's noise: {smp:?}")
            });
        }
        at += ch;
        noise.extend(smp);
    }
    (noise, s / fb)
}

/// Decoded audio kept alive with noise as its idle fill: through a pause and a seek the
/// wire carries the sink's own noise, at -100 dBFS (21,475 LSB RMS in S32), and the stream's
/// frames bit-exact and in order around it; the PCM is never dropped. Off keep-alive the
/// same setting puts no noise on the wire.
#[test]
fn decoded_audio_kept_alive_on_noise_carries_noise_and_the_stream_bit_exact() {
    let s = Settings {
        audio_idle_pcm: PcmIdle::Noise,
        ..settings()
    };
    let mut t = with_settings(s.clone(), 24 * 30, decoded_kept_alive);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(800)));
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    std::thread::sleep(Duration::from_millis(300));
    t.p.play();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
        && s.position > Duration::from_millis(1400)));
    // analysed out of the fake's lock: the audio thread plays on meanwhile
    let (paused, _) = noise_and_stream(&Wire::of(&t), 1023);
    t.p.seek(4.0, false);
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
        && s.position > Duration::from_millis(4600)));
    t.p.stop();
    let ev = events_until(&t.rx, &PlayerEvent::Stopped, Duration::from_secs(5));
    assert_eq!(ev.last(), Some(&PlayerEvent::Stopped), "{ev:?}");
    let w = Wire::of(&t);
    assert_eq!(w.frame_bytes, 8, "stereo S32");
    let (noise, stream) = noise_and_stream(&w, 1023);
    // the pause's 300 ms at least, in noise
    assert!(paused.len() >= 2 * 48_000 * 3 / 10, "{}", paused.len());
    assert!(
        noise.len() > paused.len(),
        "the seek's idle in noise too: {} samples after the pause's {}",
        noise.len(),
        paused.len()
    );
    assert!(stream >= 48_000 * 2, "{stream} frames of the stream");
    let rms =
        (noise.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / noise.len() as f64).sqrt();
    assert!((rms / 21_474.8 - 1.0).abs() < 0.03, "{rms} LSB RMS");
    assert!(
        noise.iter().all(|v| v.unsigned_abs() <= 74_400),
        "within 3.46 sigma"
    );
    assert!(w.idle_written > 0);
    assert_eq!(w.counts, (1, 0, 0), "never dropped");
    drop(t);

    // keep-alive off: a pause drops the PCM as before, and nothing on the wire is noise
    let s = Settings {
        audio_keep_alive: KeepAlive::Off,
        ..s
    };
    let mut t = with_settings(s, 24 * 30, decoded_kept_alive);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(800)));
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    std::thread::sleep(Duration::from_millis(200));
    t.p.play();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
        && s.position > Duration::from_millis(1400)));
    t.p.stop();
    let _ = events_until(&t.rx, &PlayerEvent::Stopped, Duration::from_secs(5));
    let p = t.audio().pcm();
    let packed: Vec<i64> = p.packed.clone();
    for (k, f) in p.wire.chunks_exact(p.frame_bytes).enumerate() {
        let v = i64::from_le_bytes(f[..8].try_into().unwrap_or_default());
        assert!(
            v == 0 || packed.contains(&v),
            "frame {k} is neither silence nor the stream's: {f:02x?}"
        );
    }
    assert_eq!(p.idle_written, 0);
}

/// Noise is for decoded audio only: with it set, IEC 61937 wires kept alive carry their
/// own idle fill (pause bursts) and the stream's bursts, nothing else.
#[test]
fn noise_never_reaches_an_iec_61937_wire() {
    let s = Settings {
        audio_idle_pcm: PcmIdle::Noise,
        ..settings()
    };
    let mut t = with_settings(s, 24 * 30, kept_alive);
    t.started("film.mkv");
    assert!(wait_for(&t.p, |s| s.position > Duration::from_millis(800)));
    t.p.pause();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Paused));
    std::thread::sleep(Duration::from_millis(200));
    t.p.play();
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
        && s.position > Duration::from_millis(1400)));
    t.p.seek(4.0, false);
    assert!(wait_for(&t.p, |s| s.state == PlayerState::Playing
        && s.position > Duration::from_millis(4600)));
    t.p.stop();
    let _ = events_until(&t.rx, &PlayerEvent::Stopped, Duration::from_secs(5));
    let p = t.audio().pcm();
    let pieces = pieces(&p, AC3.0, 3, AC3.1);
    assert!(pieces.iter().any(|x| matches!(x, Piece::Pause { .. })));
    assert!(p.idle_written > 0);
}

/// How long the wake-up tests watch the control thread do nothing (it went round its loop
/// every 50 ms before it slept: 200 times in 10 s, idle or paused; now none).
const IDLE_WATCH: Duration = Duration::from_secs(2);

/// Idle, with no file, the control thread waits for a command: it doesn't go round its loop
/// by itself, and a command is still taken at once.
#[test]
fn the_control_thread_sleeps_without_a_file() {
    let (mut p, _display, _backend, rx) = setup(24);
    std::thread::sleep(Duration::from_millis(100));
    let before = p.turns();
    std::thread::sleep(IDLE_WATCH);
    let idle = p.turns() - before;
    eprintln!("control thread: {idle} turns in {IDLE_WATCH:?} with no file");
    let t0 = Instant::now();
    p.cycle_audio();
    let ev = events_until(
        &rx,
        &PlayerEvent::TrackDone(Err(TrackRefusal::NoSuchTrack)),
        Duration::from_secs(2),
    );
    assert_eq!(
        ev.last(),
        Some(&PlayerEvent::TrackDone(Err(TrackRefusal::NoSuchTrack)))
    );
    eprintln!("answered in {:?}", t0.elapsed());
    assert!(t0.elapsed() < Duration::from_millis(500));
    assert!(idle <= 1, "{idle} turns while idle");
}

/// Paused, the control thread waits too; the file's end, when it comes, still wakes it.
#[test]
fn the_control_thread_sleeps_while_paused_and_wakes_for_the_end() {
    let (mut p, display, _backend, rx) = setup(24 * 3);
    p.open(Path::new("short.mkv"));
    let ev = events_until(&rx, &PlayerEvent::Started, Duration::from_secs(10));
    assert!(ev.contains(&PlayerEvent::Started), "{ev:?}");
    p.pause();
    assert!(wait_for(&p, |s| s.state == PlayerState::Paused));
    std::thread::sleep(Duration::from_millis(100));
    let before = p.turns();
    std::thread::sleep(IDLE_WATCH);
    let paused = p.turns() - before;
    eprintln!("control thread: {paused} turns in {IDLE_WATCH:?} paused");
    p.play();
    let ev = events_until(&rx, &PlayerEvent::Ended, Duration::from_secs(10));
    assert_eq!(ev.last(), Some(&PlayerEvent::Ended), "{ev:?}");
    assert_eq!(p.status().state, PlayerState::Ended);
    back_in_the_ui_mode(&display);
    assert!(paused <= 1, "{paused} turns while paused");
}

mod follow;
