// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The player's threads against the fake backend and the fake display: open, the mode
//! switch, playing to the end, seeking, pausing, stopping and failing, each ending with the
//! screen back in the UI mode. Without audio the fake display's clock is virtual (it
//! advances one refresh per event), so those check the hand-offs and the bookkeeping. With
//! audio it follows the system clock, because the audio thread sleeps in real time and the
//! virtual PCM plays by the display's clock.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tern_core::chapters::{Chapter, ChapterStep};
use tern_core::mode::{FrameRate, ModeKey, ModeTiming, TYPE_PREFERRED};
use tern_core::settings::Settings;
use tern_core::status::{Dynamic, PlayerControl, PlayerEvent, PlayerState};
use tern_display::fake::{FakeDevice, FakeState};
use tern_display::{Display, DisplayConfig};

use crate::Player;
use crate::fake::{Chunk, FakeAudio, FakeBackend};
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
        let s = settings();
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
fn without_chapters_up_and_down_seek_a_minute() {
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
        wait_for(&p, |s| near(s.position, 260)),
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

#[test]
fn a_broken_file_fails_without_touching_the_screen() {
    let (mut p, display, _backend, rx) = setup(10);
    p.open(Path::new("bad.broken"));
    let events = events_until(&rx, &PlayerEvent::Ended, Duration::from_secs(10));
    assert!(
        matches!(events.last(), Some(PlayerEvent::Failed(m)) if m.contains("invalid data")),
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
    let mut t = Test::with_audio(48, 24, |c| FakeAudio {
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
    let want = 30 * 833 * 192_000 / 1_000_000;
    assert_eq!(pcm.lead_ins.first(), Some(&want));
}

#[test]
fn a_busy_display_keeps_the_frame_for_the_next_refresh() {
    let mut t = Test::new(48, false, |_, _| {});
    t.started("film.mkv");
    t.fake.lock().unwrap().busy_commits = 5;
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
        matches!(ev.last(), Some(PlayerEvent::Failed(m)) if m.contains("in a row")),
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
    out
}

fn with_subs(t: &mut Test, mode: SubtitleMode) {
    t.p.configure(&Settings {
        subtitle_mode: mode,
        ..settings()
    });
}

#[test]
fn forced_only_shows_the_forced_pictures_on_their_frames() {
    let mut t = Test::new(80, false, |b, _| {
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
    assert_eq!(
        plane_changes(&t.fake),
        [(0, 0), (10, 200), (20, 0), (50, 400), (60, 0)],
        "each change in the commit of the frame at the cue's start or end"
    );
}

#[test]
fn a_full_track_shows_each_picture_until_the_next() {
    let mut t = Test::new(60, false, |b, _| {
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
    assert_eq!(
        plane_changes(&t.fake),
        [(0, 0), (10, 200), (20, 300), (25, 0)]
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
    use crate::subs::{Cues, NoTextRenderer, Stage};
    use tern_core::subtitle::TextRenderer;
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
        Box::new(NoTextRenderer::default()),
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
    assert!(cues.for_frame(1_500_000).is_some());
    // the third: over the budget, a clear
    assert!(cues.for_frame(3_500_000).is_none());
    // the first two shown and gone: room again
    let c = cue(4_000_000, None, 300, false);
    stage.packet(meta(&c), FakePacket::subtitle(c), &display, &cues, true);
    let (_, buf) = cues.for_frame(4_500_000).expect("made");
    assert_eq!(buf.width(), 300);
    // the stub renderer draws nothing and says so once
    let mut r = NoTextRenderer::default();
    let ev = tern_core::subtitle::TextEvent {
        start_us: 0,
        end_us: Some(1),
        ass: "0,0,Default,,0,0,0,,Hello".into(),
    };
    r.header("[Script Info]");
    assert!(r.render(&[&ev], (1920, 1080)).is_empty());
    assert!(!r.ready());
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
