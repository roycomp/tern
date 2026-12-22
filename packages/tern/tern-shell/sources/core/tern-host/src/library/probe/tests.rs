// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The probe's threads with a stand-in probe (FFmpeg's is the Pi's: its device checklist):
//! the cache, the timeout, one probe at a time; and the facts as the API has them, for
//! Dolby Vision, HDR10, HDR10+, HLG, SDR, Atmos and DTS:X.

use super::*;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use tern_api::library::Kind;
use tern_api::playback::status::Dynamic as ApiDynamic;
use tern_api::playback::tracks::{Bitstream, Layout};
use tern_core::audio::AudioStream;
use tern_core::hdr::{ContentLight, MasteringDisplay, Rational};
use tern_core::iec61937::Codec;
use tern_core::mode::FrameRate;
use tern_core::status::Dynamic;
use tern_core::subtitle::SubtitleStream;
use tern_media::backend::{MediaInfo, VideoStream};

/// A video stream of the size and range given, with `dovi`'s record.
fn video(codec: &str, dynamic: Dynamic, dovi: Option<u32>) -> VideoStream {
    VideoStream {
        index: 0,
        codec: codec.into(),
        hevc: codec == "hevc",
        width: 3840,
        height: 2160,
        rate: FrameRate::new(24000, 1001),
        bit_depth: 10,
        dynamic,
        mastering: Some(MasteringDisplay {
            max_luminance: Rational {
                num: 10_000_000,
                den: 10_000,
            },
            has_luminance: true,
            ..MasteringDisplay::default()
        }),
        light: Some(ContentLight {
            max_cll: 1200,
            max_fall: 300,
        }),
        dovi,
        sar: (1, 1),
        colour: Default::default(),
    }
}

fn facts(v: VideoStream) -> FileFacts {
    FileFacts {
        media: MediaInfo {
            format: "matroska,webm".into(),
            duration_us: 7_384_000_000,
            video: Some(v),
            audio: vec![
                AudioStream {
                    index: 1,
                    name: "truehd".into(),
                    codec: Some(Codec::TrueHd),
                    rate: 48000,
                    channels: 8,
                    channel_mask: 0x63f,
                    atmos: true,
                    default: true,
                    language: "eng".into(),
                    title: "Atmos".into(),
                    ..AudioStream::default()
                },
                AudioStream {
                    index: 2,
                    name: "dts".into(),
                    codec: Some(Codec::DtsHd { hd_ma: true }),
                    rate: 48000,
                    channels: 8,
                    language: "ger".into(),
                    ..AudioStream::default()
                },
                AudioStream {
                    index: 3,
                    name: "ac3".into(),
                    codec: Some(Codec::Ac3),
                    channels: 2,
                    language: "eng".into(),
                    title: "Commentary".into(),
                    ..AudioStream::default()
                },
            ],
            subtitles: vec![
                SubtitleStream {
                    index: 4,
                    name: "hdmv_pgs_subtitle".into(),
                    language: "eng".into(),
                    forced: true,
                    ..SubtitleStream::default()
                },
                SubtitleStream {
                    index: 5,
                    name: "subrip".into(),
                    language: "fre".into(),
                    default: true,
                    ..SubtitleStream::default()
                },
            ],
            ..MediaInfo::default()
        },
        video_profile: Some("Main 10".into()),
        dovi_level: Some(6),
        hdr10_plus: false,
        dts_x: vec![2],
    }
}

const PATH: &str = "/media/network/films/A Film (2020)/A Film (2020) 2160p.mkv";

#[test]
fn a_dolby_vision_file_s_facts_as_the_api_has_them() {
    let info = file_info(
        Path::new(PATH),
        52_000_000_000,
        &facts(video("hevc", Dynamic::Hdr10, Some(801))),
    );
    assert_eq!(info.name, "A Film (2020) 2160p.mkv");
    assert_eq!(info.container, "matroska,webm");
    assert_eq!(info.size, 52_000_000_000);
    assert_eq!(info.duration, Some(Duration::from_micros(7_384_000_000)));
    let v = info.video.expect("its video");
    assert_eq!(
        (
            v.codec.as_str(),
            v.profile.as_deref(),
            v.width,
            v.height,
            v.bit_depth
        ),
        ("hevc", Some("Main 10"), 3840, 2160, 10)
    );
    assert_eq!(v.frame_rate, api_status::Rational::new(24000, 1001));
    assert_eq!(v.dynamic, ApiDynamic::Hdr10);
    assert_eq!(
        v.dolby_vision,
        Some(DolbyVisionInfo {
            profile: 8,
            level: Some(6),
            compatibility: 1,
            base: Some(ApiDynamic::Hdr10),
        })
    );
    assert!(!v.hdr10_plus);
    assert_eq!(
        (v.max_luminance, v.max_cll, v.max_fall),
        (Some(1000), Some(1200), Some(300))
    );
    let a = &info.audio;
    assert_eq!(a.len(), 3);
    assert_eq!(
        (a[0].codec.as_str(), a[0].format, a[0].atmos, a[0].dts_x),
        ("truehd", Some(Bitstream::TrueHd), true, false)
    );
    assert_eq!(a[0].layout, Some(Layout { main: 7, lfe: 1 }));
    assert_eq!(a[0].language_code.as_deref(), Some("eng"));
    assert!(a[0].flags.default);
    assert_eq!(a[0].id, conv::track_id(1));
    assert_eq!(
        (a[1].format, a[1].dts_x, a[1].language_code.as_deref()),
        (Some(Bitstream::DtsHdMa), true, Some("deu"))
    );
    assert!(
        a[2].flags.commentary,
        "by its title, as the player's choice has it"
    );
    let s = &info.subtitles;
    assert_eq!(
        (
            s[0].pictures,
            s[0].flags.forced,
            s[1].pictures,
            s[1].flags.default
        ),
        (true, true, false, true)
    );
    assert_eq!(s[1].language_code.as_deref(), Some("fra"));
}

/// Profile 5 has no compatible base layer; 8.4 is HLG's; HDR10+, HLG and SDR alone.
#[test]
fn each_range_s_facts() {
    let base = |dovi| {
        file_info(
            Path::new(PATH),
            1,
            &facts(video("hevc", Dynamic::Sdr, Some(dovi))),
        )
        .video
        .and_then(|v| v.dolby_vision)
        .map(|d| (d.profile, d.compatibility, d.base))
    };
    assert_eq!(base(500), Some((5, 0, None)));
    assert_eq!(base(804), Some((8, 4, Some(ApiDynamic::Hlg))));
    assert_eq!(base(802), Some((8, 2, Some(ApiDynamic::Sdr))));
    assert_eq!(base(706), Some((7, 6, Some(ApiDynamic::Hdr10))));
    let mut plus = facts(video("hevc", Dynamic::Hdr10, None));
    plus.hdr10_plus = true;
    let v = file_info(Path::new(PATH), 1, &plus).video.expect("video");
    assert!(v.hdr10_plus && v.dolby_vision.is_none());
    for (d, want) in [
        (Dynamic::Hlg, ApiDynamic::Hlg),
        (Dynamic::Sdr, ApiDynamic::Sdr),
    ] {
        let mut f = facts(video("h264", d, None));
        f.dovi_level = None;
        if let Some(v) = f.media.video.as_mut() {
            v.mastering = None;
            v.light = None;
        }
        let v = file_info(Path::new(PATH), 1, &f).video.expect("video");
        assert_eq!(v.dynamic, want);
        assert_eq!((v.max_luminance, v.max_cll, v.max_fall), (None, None, None));
    }
    // a file without video, or a time
    let mut none = facts(video("hevc", Dynamic::Sdr, None));
    none.media.video = None;
    none.media.duration_us = 0;
    let info = file_info(Path::new(PATH), 1, &none);
    assert!(info.video.is_none() && info.duration.is_none());
}

/// What the stand-in probe was asked, and how long it takes: a while, or until let go.
#[derive(Clone, Default)]
struct Stand {
    asked: Arc<AtomicUsize>,
    slow: Arc<Mutex<Duration>>,
    held: Arc<Mutex<Option<Receiver<()>>>>,
}

impl Stand {
    fn probe(&self) -> ProbeFn {
        let s = self.clone();
        Arc::new(move |path: &Path| {
            s.asked.fetch_add(1, Ordering::SeqCst);
            let wait = *s.slow.lock().expect("slow");
            std::thread::sleep(wait);
            if let Some(go) = s.held.lock().expect("held").as_ref() {
                // let go: the test dropped its end
                let _ = go.recv_timeout(Duration::from_secs(30));
            }
            if path.ends_with("notes.txt") {
                return Err(ProbeFailure::NotMedia);
            }
            if path.ends_with("gone.mkv") {
                return Err(ProbeFailure::Unreadable);
            }
            Ok(facts(video("hevc", Dynamic::Hdr10, None)))
        })
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    /// Holds each probe until what it returns is dropped.
    fn hold(&self) -> mpsc::Sender<()> {
        let (go, held) = mpsc::channel();
        *self.held.lock().expect("held") = Some(held);
        go
    }
}

/// Waits for `done`, however long the machine takes to get there (30 s at most).
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

struct Rig {
    prober: Prober,
    ask: ProbeAsk,
    heard: Receiver<LibraryNote>,
}

impl Rig {
    fn new(stand: &Stand, within: Duration) -> Rig {
        let (tx, heard) = mpsc::channel();
        let tx = Mutex::new(tx);
        let notify: Notify = Arc::new(move |n| {
            if let Ok(t) = tx.lock() {
                let _ = t.send(n);
            }
        });
        let prober = Prober::start(stand.probe(), notify, within).expect("started");
        let ask = prober.asker().expect("its way");
        Rig { prober, ask, heard }
    }

    /// Asks for `path`'s information (row `file`, of `size`), and waits for the answer.
    fn info(&self, file: i64, path: &str, size: u64) -> (Answer, Duration) {
        let start = Instant::now();
        self.ask
            .ask(ProbeJob {
                id: QueryId(file as u64),
                item: ItemId(file as u64),
                file: FileId(file),
                path: PathBuf::from(path),
                size,
                mtime_ns: 1_000,
                reply: None,
            })
            .expect("asked");
        loop {
            match self.heard.recv_timeout(Duration::from_secs(10)) {
                Ok(LibraryNote::Event(LibraryEvent::FileInfo { id, info, .. }, _))
                    if id == QueryId(file as u64) =>
                {
                    return (info, start.elapsed());
                }
                Ok(_) => {}
                Err(e) => panic!("no answer: {e}"),
            }
        }
    }
}

/// The second ask of a file is the cache's; a file changed since (its size) is probed
/// again; a file not media is kept as such, one that couldn't be read isn't.
#[test]
fn answers_are_cached_per_file_size_and_time() {
    let stand = Stand::default();
    let r = Rig::new(&stand, Duration::from_secs(5));
    let (a, _) = r.info(1, PATH, 10);
    assert_eq!(a.expect("information").size, 10);
    assert_eq!(stand.asked(), 1);
    *stand.slow.lock().expect("slow") = Duration::from_millis(300);
    let (a, took) = r.info(1, PATH, 10);
    assert!(a.is_ok());
    assert_eq!(stand.asked(), 1, "the cache's");
    assert!(took < Duration::from_millis(250), "{took:?}");
    let (a, _) = r.info(1, PATH, 11);
    assert_eq!(a.expect("information").size, 11);
    assert_eq!(stand.asked(), 2, "its size changed: probed again");
    *stand.slow.lock().expect("slow") = Duration::ZERO;
    let notes = "/media/network/films/notes.txt";
    for _ in 0..2 {
        assert_eq!(
            r.info(2, notes, 5).0,
            Err(LibraryError::Probe(ProbeError::NotMedia))
        );
    }
    assert_eq!(stand.asked(), 3, "not media: kept");
    let gone = "/media/network/films/gone.mkv";
    for _ in 0..2 {
        assert_eq!(
            r.info(3, gone, 5).0,
            Err(LibraryError::Probe(ProbeError::Unreadable))
        );
    }
    assert_eq!(stand.asked(), 5, "unreadable: asked again");
    let _ = Kind::Films;
}

/// A probe past the wait is `TimedOut`; another ask while it is held is too, at once,
/// without a second probe; its answer, once there, is kept for the next ask.
#[test]
fn a_slow_probe_times_out_and_its_answer_is_kept() {
    let within = Duration::from_secs(1);
    let stand = Stand::default();
    let go = stand.hold();
    let mut r = Rig::new(&stand, within);
    let (a, took) = r.info(1, PATH, 10);
    assert_eq!(a, Err(LibraryError::Probe(ProbeError::TimedOut)));
    assert!(took >= within, "{took:?}");
    // the probe's thread has the lowest priority: it may begin only now
    until("the probe begun", || stand.asked() == 1);
    let other = "/media/network/films/Other (2021)/Other (2021).mkv";
    let (a, took) = r.info(2, other, 10);
    assert_eq!(a, Err(LibraryError::Probe(ProbeError::TimedOut)));
    assert!(took < within, "at once: {took:?}");
    assert_eq!(stand.asked(), 1, "one probe at a time");
    drop(go);
    // `TimedOut` until the late answer is there, then it
    until("the late answer", || r.info(1, PATH, 10).0.is_ok());
    assert_eq!(stand.asked(), 1, "kept, not probed again");
    drop(r.ask);
    r.prober.stop(Duration::from_secs(2));
}

/// Past [`PROBE_JOBS`] waiting, an ask is `Busy`.
#[test]
fn a_full_queue_is_busy() {
    let stand = Stand::default();
    *stand.slow.lock().expect("slow") = Duration::from_millis(200);
    let r = Rig::new(&stand, Duration::from_secs(5));
    let job = |n: i64| ProbeJob {
        id: QueryId(n as u64),
        item: ItemId(n as u64),
        file: FileId(n),
        path: PathBuf::from(PATH),
        size: 1,
        mtime_ns: 1,
        reply: None,
    };
    let answers: Vec<_> = (1..=PROBE_JOBS as i64 + 3)
        .map(|n| r.ask.ask(job(n)))
        .collect();
    assert!(answers.contains(&Err(LibraryError::Busy)), "{answers:?}");
    let Rig {
        mut prober, ask, ..
    } = r;
    drop(ask);
    prober.stop(Duration::from_secs(5));
}

/// With no job, the jobs' thread sleeps (it looked every 50 ms before: 40 times in 2 s); a
/// job is answered at once, and the end too, though a way to ask is still held.
#[test]
fn the_jobs_thread_sleeps_until_a_job_or_the_end() {
    use crate::threads::probe;
    let stand = Stand::default();
    let mut r = Rig::new(&stand, Duration::from_secs(5));
    let id = probe::id_of("library-probe");
    assert!(r.info(1, PATH, 10).0.is_ok());
    std::thread::sleep(Duration::from_millis(100));
    let before = probe::sleeps(id);
    std::thread::sleep(Duration::from_secs(2));
    let idle = probe::sleeps(id) - before;
    eprintln!("library-probe: {idle} wake-ups in 2 s with no job");
    let (a, took) = r.info(1, PATH, 10);
    eprintln!("library-probe: answered from the cache in {took:?}");
    assert!(a.is_ok() && took < Duration::from_millis(500), "{took:?}");
    let t0 = Instant::now();
    r.prober.stop(Duration::from_secs(5));
    eprintln!("library-probe: stopped in {:?}", t0.elapsed());
    assert!(t0.elapsed() < Duration::from_millis(500));
    assert!(idle <= 1, "{idle} wake-ups while idle");
}

/// While a file is probed the jobs' thread sleeps too; told to stop then, it ends at once,
/// the probe left to its read: a job it waited on is dropped unanswered, its bell rung.
#[test]
fn a_stop_during_a_probe_ends_the_jobs_thread_at_once() {
    use crate::threads::probe;
    let stand = Stand::default();
    *stand.slow.lock().expect("slow") = Duration::from_millis(1500);
    let mut r = Rig::new(&stand, Duration::from_secs(5));
    let id = probe::id_of("library-probe");
    let (tx, rx) = mpsc::sync_channel(1);
    let (rung, bell) = mpsc::channel();
    r.ask
        .ask(ProbeJob {
            id: QueryId(0),
            item: ItemId(1),
            file: FileId(1),
            path: PathBuf::from(PATH),
            size: 1,
            mtime_ns: 1,
            reply: Some(Reply::new(tx, move || {
                let _ = rung.send(());
            })),
        })
        .expect("asked");
    while stand.asked() == 0 {
        std::thread::sleep(Duration::from_millis(1));
    }
    std::thread::sleep(Duration::from_millis(50));
    let before = probe::sleeps(id);
    std::thread::sleep(Duration::from_millis(500));
    let waiting = probe::sleeps(id) - before;
    eprintln!("library-probe: {waiting} wake-ups in 0.5 s of a probe");
    assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Empty));
    let t0 = Instant::now();
    r.prober.stop(Duration::from_millis(400));
    assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    assert_eq!(bell.try_recv(), Ok(()), "its bell rung");
    assert!(t0.elapsed() < Duration::from_millis(900), "the probe left");
    assert!(waiting <= 1, "{waiting} wake-ups while a file is probed");
}
