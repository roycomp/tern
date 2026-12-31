// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The probe against tern-api's fake core and fake display, one refresh a step, with a
//! painter that records what it is asked (no GL on the build machine).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use tern_api::browse::EntryKind;
use tern_api::display::Mode;
use tern_api::fake::{FakeCore, FakeDisplay, FakeVideo};
use tern_api::plane::Transfer;
use tern_api::plane::fake::{fence, output};
use tern_api::plane::gpu::{BufferSet, Flip};
use tern_api::plane::tap::TapError;

use super::*;
use crate::paint::Rendered;

const PERIOD: Duration = Duration::from_nanos(16_666_667);

/// What the painter was asked.
#[derive(Default)]
struct Record {
    sets: u32,
    dropped_sets: u32,
    taps: u32,
    dropped_taps: u32,
    jobs: Vec<Job>,
}

struct TestPainter {
    r: Rc<RefCell<Record>>,
    times: Vec<(u64, f64)>,
}

impl Painter for TestPainter {
    fn can_draw(&self) -> bool {
        true
    }

    fn import_set(&mut self, set: BufferSet) -> Result<(), String> {
        self.r.borrow_mut().sets += 1;
        drop(set);
        Ok(())
    }

    fn drop_set(&mut self) {
        self.r.borrow_mut().dropped_sets += 1;
    }

    fn import_tap(&mut self, frame: TapFrame, first: bool) -> TapImport {
        self.r.borrow_mut().taps += 1;
        drop(frame);
        TapImport {
            image: Ok(()),
            external: Ok(()),
            texture_2d: first.then(|| Err("GL error 0x0502".to_string())),
            cpu_ms: 0.3,
        }
    }

    fn drop_tap(&mut self) {
        self.r.borrow_mut().dropped_taps += 1;
    }

    fn render(&mut self, _: BufferId, job: &Job, tag: u64) -> Result<Rendered, String> {
        self.r.borrow_mut().jobs.push(*job);
        // a slow pass costs a quarter of a millisecond a round
        let ms = match job.heavy {
            Some(n) => 2.0 + f64::from(n) * 0.25,
            None if job.tap => 3.0,
            None => 1.5,
        };
        self.times.push((tag, ms));
        Ok(Rendered {
            fence: if job.fence { fence().ok() } else { None },
            tap_fence: if job.tap { fence().ok() } else { None },
            cpu_ms: 0.4,
            gl_error: None,
        })
    }

    fn gpu_times(&mut self) -> Vec<(u64, f64)> {
        std::mem::take(&mut self.times)
    }
}

/// A plane that is busy for its first lends and refuses its first submissions `InUse`.
struct Flaky {
    inner: tern_api::fake::FakePlane,
    busy: u32,
    in_use: u32,
}

impl GpuPlane for Flaky {
    fn lend(&mut self) -> Result<BufferSet, PlaneError> {
        if self.busy > 0 {
            self.busy -= 1;
            return Err(PlaneError::Busy);
        }
        self.inner.lend()
    }
    fn submit(&mut self, submit: Submit) -> Result<(), SubmitError> {
        if self.in_use > 0 {
            self.in_use -= 1;
            return Err(SubmitError::InUse);
        }
        self.inner.submit(submit)
    }
    fn next(&mut self, timeout: Option<Duration>) -> Option<GpuEvent> {
        self.inner.next(timeout)
    }
    fn output(&self) -> Option<Output> {
        self.inner.output()
    }
    fn last_flip(&self) -> Option<Flip> {
        self.inner.last_flip()
    }
    fn counters(&self) -> GpuCounters {
        self.inner.counters()
    }
    fn set_tap(&mut self, on: bool) -> bool {
        self.inner.set_tap(on)
    }
    fn tap(&mut self) -> Result<TapFrame, TapError> {
        self.inner.tap()
    }
    fn untap(&mut self, tap: TapId, fence: Option<std::os::fd::OwnedFd>) {
        self.inner.untap(tap, fence)
    }
}

fn mode(width: u16, height: u16, millihertz: u32) -> Mode {
    Mode {
        width,
        height,
        millihertz,
    }
}

/// The listings the fake core gives: a share with nothing in it, two films on the card.
fn films(dir: &Path) -> Vec<(&'static str, EntryKind)> {
    match dir.to_str() {
        Some("/storage/network") => vec![("share", EntryKind::Folder)],
        Some("/storage/videos") => vec![
            ("Film 1080p.mkv", EntryKind::Video),
            ("Film 2160p.mkv", EntryKind::Video),
        ],
        Some(_) | None => Vec::new(),
    }
}

struct Harness {
    probe: Probe,
    core: FakeCore,
    display: FakeDisplay,
    plane: Box<dyn GpuPlane>,
    rec: Rc<RefCell<Record>>,
    lines: Vec<String>,
    requests: Vec<Request>,
    video: Option<FakeVideo>,
    steps: u64,
    /// Whether the tap was on when the first file was asked for.
    tap_at_open: Option<bool>,
    listings: fn(&Path) -> Vec<(&'static str, EntryKind)>,
}

impl Harness {
    fn new(file: Option<&str>) -> Harness {
        let display = FakeDisplay::new(output(mode(1920, 1080, 60_000), Transfer::Sdr));
        let plane = Box::new(display.plane());
        Harness::with_plane(file, display, plane)
    }

    fn with_plane(file: Option<&str>, display: FakeDisplay, plane: Box<dyn GpuPlane>) -> Harness {
        let rec = Rc::new(RefCell::new(Record::default()));
        let painter = TestPainter {
            r: Rc::clone(&rec),
            times: Vec::new(),
        };
        let probe = Probe::new(
            Box::new(painter),
            &FakeCore::roots(),
            file.map(PathBuf::from),
            display.now(),
        );
        Harness {
            probe,
            core: FakeCore::new(),
            display,
            plane,
            rec,
            lines: Vec::new(),
            requests: Vec::new(),
            video: None,
            steps: 0,
            tap_at_open: None,
            listings: films,
        }
    }

    fn ready(&mut self) {
        let now = self.display.now();
        self.probe
            .on_next(Next::Plane(PlaneEvent::Ready), now, &mut *self.plane);
        self.lines.extend(self.probe.take_lines());
    }

    /// One refresh: the plane's events, the probe's pass, the core's answers, the clocks on.
    fn step(&mut self) {
        let now = self.display.now();
        while let Some(e) = self.plane.next(Some(Duration::ZERO)) {
            self.probe.on_gpu(e, now, &mut *self.plane);
        }
        self.probe.tick(now, &mut *self.plane);
        for r in self.probe.take_requests() {
            self.on_request(&r);
            self.core.send(r.clone());
            self.requests.push(r);
        }
        let mut events = self.core.take_ready();
        while let Some(dir) = self.core.waiting().last().cloned() {
            let entries = (self.listings)(&dir);
            events.extend(self.core.answer(&entries));
        }
        if self.video.is_some() {
            self.core.set_counters(|c| {
                c.shown += 1;
                c.repeated += 1;
            });
        }
        events.extend(self.core.advance(PERIOD));
        for e in events {
            if let CoreEvent::Playback(PlaybackEvent::Started { .. }) = e {
                let v = FakeVideo::hevc(3840, 2160, true);
                self.display.play(v);
                self.video = Some(v);
            }
            self.probe.on_next(Next::Event(e), now, &mut *self.plane);
        }
        self.lines.extend(self.probe.take_lines());
        self.display.advance(PERIOD);
        self.steps += 1;
        if self.video.is_some() && self.steps.is_multiple_of(2) {
            self.display.next_picture();
        }
    }

    /// What the core does under the probe's requests: the decoder reopened by a seek (the
    /// taps held revoked), the video gone at a stop.
    fn on_request(&mut self, r: &Request) {
        match r {
            Request::Playback(PlaybackRequest::Open { .. }) => {
                self.tap_at_open.get_or_insert(self.display.tap_on());
            }
            Request::Playback(PlaybackRequest::SeekBy { .. }) => {
                if let Some(v) = self.video {
                    self.display.play(v);
                }
            }
            Request::Playback(PlaybackRequest::Stop { .. }) => {
                self.display.stop_video();
                self.video = None;
            }
            Request::Playback(_)
            | Request::Browse(_)
            | Request::Settings(_)
            | Request::Power(_)
            | Request::Library(_)
            // the probe asks nothing of the media sources, the setup nor subtitles online
            | Request::Sources(_)
            | Request::Setup(_) | Request::Backup(_)
            | Request::Subtitles(_) => {}
        }
    }

    fn steps(&mut self, n: u32) {
        for _ in 0..n {
            self.step();
        }
    }

    /// Steps until the probe is done; then its end, as `run` makes it.
    fn run_to_end(&mut self, max: u32) {
        for _ in 0..max {
            if self.probe.done() {
                break;
            }
            self.step();
        }
        assert!(self.probe.done(), "done within {max} refreshes");
        let now = self.display.now();
        self.probe.finish(now, &mut *self.plane);
        self.lines.extend(self.probe.take_lines());
        for r in self.probe.take_requests() {
            self.requests.push(r);
        }
    }

    fn said(&self, text: &str) -> bool {
        self.lines.iter().any(|l| l.contains(text))
    }

    fn line(&self, text: &str) -> &str {
        match self.lines.iter().find(|l| l.contains(text)) {
            Some(l) => l,
            None => panic!("no line with {text:?} in {:#?}", self.lines),
        }
    }

    fn jobs(&self) -> Vec<Job> {
        self.rec.borrow().jobs.clone()
    }
}

#[test]
fn it_finds_a_2160p_hevc_file_plays_it_through_every_phase_and_ends() {
    let mut h = Harness::new(None);
    h.ready();
    h.run_to_end(3000);
    // the journal as it would read (shown with --nocapture)
    for l in &h.lines {
        eprintln!("{l}");
    }
    // the tap was on before the first file was asked for
    assert_eq!(h.tap_at_open, Some(true));
    // the walk, the 1080p file tried, the 2160p one played
    assert!(h.said("gpu-probe: set 1: 3 buffers lent (1920x1080 AR24 modifier 0x0 pitch 7680)"));
    assert!(h.said("tap: on (asked before any file opens)"));
    assert!(h.said("walk: 4 folders listed, 2 videos found"));
    assert!(h.said("file 1 of 2: h264 1920x1080, 8 bits, 23.976 fps, Sdr"));
    assert!(h.said("file 2 of 2: hevc 3840x2160, 10 bits, 23.976 fps, Hdr10"));
    assert!(h.said("file 2: playing; the phases begin"));
    let opens = h
        .requests
        .iter()
        .filter(|r| matches!(r, Request::Playback(PlaybackRequest::Open { .. })))
        .count();
    assert_eq!(opens, 2);
    // the tap's first import, described
    let import = h.line("tap import: picture");
    assert!(import.contains("P030 modifier 0x0700000000000004 (Broadcom SAND128"));
    assert!(import.contains("EGLImage ok; external texture ok; 2D texture FAILED"));
    assert!(import.contains("Bt2020Ncl Limited Pq Bt2020, HDR (MaxCLL 1000, MaxFALL 400)"));
    // every phase's line, with the video's counters where it played
    for p in [
        "idle",
        "still rgba8",
        "still rgba16f",
        "video rgba8",
        "video rgba16f",
        "slow frames",
        "frames with no fence",
        "seek",
        "stop",
    ] {
        assert!(h.said(&format!("phase {p} (")), "phase {p}");
    }
    let video8 = h.line("phase video rgba8 (");
    assert!(video8.contains("the video: shown +"), "{video8}");
    assert!(!video8.contains("taken 0,"), "{video8}");
    assert!(h.line("phase idle (").contains("the video: no video"));
    // the special frames, the seek and the stop
    assert!(h.said("slow frame 4 of 4"));
    assert!(h.said("frame with no fence 2 of 2"));
    let seek = h.line("seek by 30 s, tap");
    assert!(seek.contains("the held tap Revoked +"), "{seek}");
    assert!(
        seek.contains("the first tap after Seeked: taken and imported"),
        "{seek}"
    );
    let stop = h.line("stop, tap");
    assert!(stop.contains("the held tap Revoked +"), "{stop}");
    assert!(stop.contains("(Stopped)"), "{stop}");
    assert!(h.said("done in"));
    // what was drawn: both precisions, the tap, slow frames fenced and not
    let jobs = h.jobs();
    assert!(jobs.iter().any(|j| j.tap && j.backdrop == Backdrop::Video));
    assert!(jobs.iter().any(|j| j.precision == Precision::Rgba16f));
    assert!(jobs.iter().any(|j| j.heavy.is_some() && j.fence));
    assert!(jobs.iter().any(|j| j.heavy.is_some() && !j.fence));
    assert!(jobs.iter().filter(|j| !j.fence).all(|j| j.heavy.is_some()));
    // the seek and the stop asked, the end clean: the tap off, nothing held, nothing imported
    assert!(
        h.requests
            .iter()
            .any(|r| matches!(r, Request::Playback(PlaybackRequest::SeekBy { .. })))
    );
    assert!(!h.display.tap_on());
    assert!(h.display.held_taps().is_empty());
    assert!(h.rec.borrow().dropped_sets >= 1);
    // no line names a file or a folder
    for l in &h.lines {
        assert!(l.starts_with("gpu-probe: "), "{l}");
        for private in ["Film", "/storage", "/var", "share"] {
            assert!(!l.contains(private), "{l}");
        }
    }
}

#[test]
fn the_slow_pass_is_aimed_from_what_the_last_one_cost() {
    let mut h = Harness::new(None);
    h.ready();
    h.run_to_end(3000);
    let rounds: Vec<u32> = h.jobs().iter().filter_map(|j| j.heavy).collect();
    assert_eq!(rounds.len(), 6, "{rounds:?}");
    assert_eq!(rounds[0], FIRST_ROUNDS);
    // the painter's cost: a quarter of a millisecond a round over the glass's own frame
    assert!((150..=170).contains(&rounds[1]), "{rounds:?}");
    // the frames with no fence aim at half the slow frames' time
    assert!(
        rounds[4] < rounds[1] && rounds[4] > rounds[1] / 3,
        "{rounds:?}"
    );
}

#[test]
fn a_revoked_set_drops_every_import_and_is_lent_again_once_ready() {
    let mut h = Harness::new(None);
    h.ready();
    // into the video phases, a tap taken
    for _ in 0..2000 {
        if h.jobs().iter().any(|j| j.tap) {
            break;
        }
        h.step();
    }
    assert!(h.jobs().iter().any(|j| j.tap));
    let dropped = h.rec.borrow().dropped_taps;
    h.display.close();
    h.steps(2);
    assert!(h.said("revoked: set 1 (Closed): every import dropped"));
    assert_eq!(h.rec.borrow().dropped_sets, 1);
    assert!(h.rec.borrow().dropped_taps > dropped);
    // nothing drawn or lent while the display is gone
    let drawn = h.jobs().len();
    h.steps(10);
    assert_eq!(h.jobs().len(), drawn);
    assert_eq!(h.rec.borrow().sets, 1);
    // back: lent again, the tap on again, drawing again
    h.display.open();
    h.ready();
    h.steps(3);
    assert_eq!(h.rec.borrow().sets, 2);
    assert!(h.said("set 2: 3 buffers lent"));
    assert!(h.display.tap_on());
    assert!(h.jobs().len() > drawn);
}

#[test]
fn an_output_change_is_told_and_a_mode_s_revoke_lends_again_at_once() {
    let mut h = Harness::new(None);
    h.ready();
    h.steps(3);
    h.display.set_transfer(Transfer::Pq);
    h.steps(2);
    assert!(h.said("output: 1920x1080@60.000 (period 16.667 ms), Pq"));
    h.display
        .set_mode(output(mode(3840, 2160, 23_976), Transfer::Pq));
    h.steps(2);
    assert!(h.said("revoked: set 1 (Mode)"));
    assert!(h.said("output: 3840x2160@23.976 (period 41.708 ms), Pq"));
    assert_eq!(
        h.rec.borrow().sets,
        2,
        "lent again without waiting for Ready"
    );
    assert!(h.display.tap_on());
}

#[test]
fn a_busy_plane_is_tried_again_and_a_buffer_in_use_passed_over() {
    let display = FakeDisplay::new(output(mode(1920, 1080, 60_000), Transfer::Sdr));
    let plane = Box::new(Flaky {
        inner: display.plane(),
        busy: 2,
        in_use: 1,
    });
    let mut h = Harness::with_plane(None, display, plane);
    h.ready();
    h.steps(40);
    assert!(h.said("lend: busy, tried again"));
    assert_eq!(h.rec.borrow().sets, 1);
    assert!(h.said("submit: a buffer was the core's still (InUse)"));
    assert!(h.display.on_screen().is_some(), "frames go on screen");
}

#[test]
fn the_file_named_by_the_environment_plays_without_a_walk() {
    let mut h = Harness::new(Some("/storage/videos/Any 1080p.mkv"));
    h.ready();
    h.steps(60);
    assert!(!h.requests.iter().any(|r| matches!(r, Request::Browse(_))));
    assert!(h.requests.iter().any(|r| matches!(
        r,
        Request::Playback(PlaybackRequest::Open { path, .. })
            if path == Path::new("/storage/videos/Any 1080p.mkv")
    )));
    assert!(h.said("file: named by the environment, no walk"));
    assert!(h.said("file 1: playing"), "taken whatever it is");
    assert!(h.lines.iter().all(|l| !l.contains("Any 1080p")));
}

#[test]
fn nothing_to_play_ends_with_a_skipped_line() {
    let mut h = Harness::new(None);
    h.listings = |_| Vec::new();
    h.ready();
    h.run_to_end(200);
    assert!(h.said("walk: 3 folders listed, 0 videos found"));
    assert!(h.said("SKIPPED playback: no video found through the places"));
    assert!(h.said("phase idle ("));
    assert!(!h.display.tap_on());
}

#[test]
fn a_file_that_fails_is_passed_over() {
    let mut h = Harness::new(None);
    h.listings = |dir| match dir.to_str() {
        Some("/storage/videos") => vec![
            ("fail.mkv", EntryKind::Video),
            ("Film 2160p.mkv", EntryKind::Video),
        ],
        Some(_) | None => Vec::new(),
    };
    h.ready();
    h.steps(120);
    assert!(h.said("file 1: ended Failed"));
    assert!(h.said("file 2: playing"));
}
