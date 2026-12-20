// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A file's information (`LibraryRequest::FileInfo`): the worker finds the item's file in
//! the store and hands it here; the probe (`tern_media::probe`, FFmpeg's on the Pi) reads it.
//!
//! - **Two threads:** `library-probe` takes the jobs ([`PROBE_JOBS`] wait at most: `Busy`
//!   past them), answers from the cache, and waits for `library-ffprobe`, which probes one
//!   file at a time at the lowest priority (nice 19: `crate::nice`), so a probe while a file
//!   plays takes only what playback leaves. Both sleep until there is work or the end.
//! - **A timeout:** an answer not there within the request's wait
//!   (`tern_api::library::PROBE_WITHIN`) is `TimedOut`; the probe goes on (FFmpeg's read
//!   can't be cut short: a share may hold it in the kernel), its answer kept for the next
//!   ask; a job while it is still held is `TimedOut` at once (never two probes at a time).
//! - **The cache:** an answer (a file's information, or not media) kept per file with the
//!   size and time the store has for it, so the second ask is instant and a file changed
//!   since (rescanned) is probed again; [`CACHED`] at most, the least recently asked go
//!   first. A failure to read isn't kept.
//!
//! - **The library's own asks:** the TMDB thread reads the lengths of the films' versions
//!   through the same threads (`super::runtimes`): its job has a way of its own for the
//!   answer ([`ProbeJob::reply`]) instead of a UI's query, and waits in the same queue,
//!   one probe at a time with a UI's.
//!
//! The journal says a probe's failures and timeouts, never a path or a title.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tern_api::library::{
    AudioInfo, DolbyVisionInfo, FileInfo, ItemId, LibraryError, LibraryEvent, ProbeError, QueryId,
    SubtitleInfo, VideoInfo,
};
use tern_api::playback::{status as api_status, tracks as api_tracks};
use tern_core::{language, pcm};
use tern_library::store::FileId;
use tern_media::probe::{FileFacts, ProbeFailure};

use super::{LibraryNote, Notify, threads};
use crate::api as conv;

/// Jobs waiting at most.
pub(crate) const PROBE_JOBS: usize = 4;
/// Answers kept at most.
pub(crate) const CACHED: usize = 64;

/// The probe: `tern_media::probe::probe` in the program, a stand-in in a test.
pub(crate) type ProbeFn = Arc<dyn Fn(&Path) -> Result<FileFacts, ProbeFailure> + Send + Sync>;

/// A file to tell about, as the store has it.
pub(crate) struct ProbeJob {
    pub(crate) id: QueryId,
    pub(crate) item: ItemId,
    pub(crate) file: FileId,
    pub(crate) path: PathBuf,
    pub(crate) size: u64,
    pub(crate) mtime_ns: i64,
    /// Where the answer goes when the library asks for itself (`super::runtimes`); none: to
    /// the UI that asked, as `LibraryEvent::FileInfo` of `id` and `item`.
    pub(crate) reply: Option<Reply>,
}

/// The library's own way to an answer: its channel, and a bell rung once the answer is there
/// or once none will come (the job dropped unanswered, at the end).
pub(crate) struct Reply {
    to: Option<SyncSender<Answer>>,
    ring: Box<dyn Fn() + Send>,
}

impl Reply {
    pub(crate) fn new(to: SyncSender<Answer>, ring: impl Fn() + Send + 'static) -> Reply {
        Reply {
            to: Some(to),
            ring: Box::new(ring),
        }
    }

    fn answer(self, a: Answer) {
        if let Some(to) = &self.to {
            // one answer for one ask: its room is there (gone: no longer waited for)
            let _ = to.try_send(a);
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        // the channel closed before the bell, so whoever it wakes sees that
        drop(self.to.take());
        (self.ring)();
    }
}

/// What the jobs' thread waits for with nothing to do.
enum Ask {
    Job(ProbeJob),
    /// Look at `stop`.
    Stop,
}

/// What it waits for while a file is probed.
enum Done {
    Answer(Key, Answer),
    /// Look at `stop`.
    Stop,
}

/// A file as cached: its row, size and time.
type Key = (FileId, u64, i64);
pub(crate) type Answer = Result<Box<FileInfo>, LibraryError>;

/// The worker's way to the probe.
#[derive(Clone)]
pub(crate) struct ProbeAsk(SyncSender<Ask>);

impl ProbeAsk {
    /// A job for the probe; `Busy` when [`PROBE_JOBS`] wait.
    pub(crate) fn ask(&self, job: ProbeJob) -> Result<(), LibraryError> {
        self.0.try_send(Ask::Job(job)).map_err(|e| match e {
            TrySendError::Full(_) => LibraryError::Busy,
            TrySendError::Disconnected(_) => LibraryError::Probe(ProbeError::NoProbe),
        })
    }
}

/// The two threads. Stopped (or dropped) once every [`ProbeAsk`] is gone: both joined within
/// a while (the probe left if a share holds it).
pub(crate) struct Prober {
    stop: Arc<AtomicBool>,
    jobs: Option<SyncSender<Ask>>,
    /// The probe's answers' channel, to say the end on (weak: it closes with the probe's
    /// thread).
    done: Weak<Sender<Done>>,
    outer: Option<JoinHandle<()>>,
    inner: Option<JoinHandle<()>>,
}

impl Prober {
    pub(crate) fn start(
        probe: ProbeFn,
        notify: Notify,
        within: Duration,
    ) -> std::io::Result<Prober> {
        let (jobs_tx, jobs_rx) = mpsc::sync_channel::<Ask>(PROBE_JOBS);
        // one probe at a time: while one is unanswered, a job is answered TimedOut at once
        let (ask_tx, ask_rx) = mpsc::sync_channel::<(Key, PathBuf)>(1);
        let (done_tx, done_rx) = mpsc::channel::<Done>();
        let done_tx = Arc::new(done_tx);
        let done = Arc::downgrade(&done_tx);
        let inner = threads::spawn("library-ffprobe", move || {
            for (key, path) in ask_rx {
                let answer = answer_of(&path, key.1, probe(&path));
                if done_tx.send(Done::Answer(key, answer)).is_err() {
                    break;
                }
            }
        })?;
        let stop = Arc::new(AtomicBool::new(false));
        let mut p = Prober {
            stop: stop.clone(),
            jobs: Some(jobs_tx),
            done,
            outer: None,
            inner: Some(inner),
        };
        let outer = Outer {
            cache: Vec::new(),
            held: None,
            stop,
            ask: ask_tx,
            done: done_rx,
            notify,
            within,
        };
        p.outer = Some(threads::spawn("library-probe", move || outer.run(jobs_rx))?);
        Ok(p)
    }

    /// The worker's way to it (none once stopped).
    pub(crate) fn asker(&self) -> Option<ProbeAsk> {
        self.jobs.clone().map(ProbeAsk)
    }

    /// Stops both: the jobs' thread at once (a job it waits on unanswered), the probe once
    /// its file is read (left if a share holds it).
    pub(crate) fn stop(&mut self, patience: Duration) {
        self.stop.store(true, Ordering::SeqCst);
        // the jobs' thread woken wherever it waits, to look at `stop`: for a job (the queue
        // full: one wakes it) or for the probe
        if let Some(jobs) = self.jobs.take() {
            let _ = jobs.try_send(Ask::Stop);
        }
        if let Some(done) = self.done.upgrade() {
            let _ = done.send(Done::Stop);
        }
        if let Some(t) = self.outer.take() {
            super::join_within(t, patience, "probe");
        }
        if let Some(t) = self.inner.take() {
            super::join_within(t, patience, "FFmpeg probe");
        }
    }
}

impl Drop for Prober {
    fn drop(&mut self) {
        self.stop(super::SCANNER_PATIENCE);
    }
}

struct Outer {
    /// The answers kept, the latest asked last.
    cache: Vec<(Key, Answer)>,
    /// The probe asked and not answered yet.
    held: Option<Key>,
    stop: Arc<AtomicBool>,
    ask: SyncSender<(Key, PathBuf)>,
    done: Receiver<Done>,
    notify: Notify,
    within: Duration,
}

impl Outer {
    fn run(mut self, jobs: Receiver<Ask>) {
        while let Ok(Ask::Job(job)) = jobs.recv() {
            if self.stop.load(Ordering::SeqCst) {
                break;
            }
            let key = (job.file, job.size, job.mtime_ns);
            let Some(info) = self.answer(key, &job.path) else {
                break;
            };
            if let Some(reply) = job.reply {
                reply.answer(info);
                continue;
            }
            (self.notify)(LibraryNote::Event(
                LibraryEvent::FileInfo {
                    id: job.id,
                    item: job.item,
                    info,
                },
                Vec::new(),
            ));
        }
    }

    /// The answer for `key` (none when told to stop meanwhile).
    fn answer(&mut self, key: Key, path: &Path) -> Option<Answer> {
        // late answers (a probe that timed out) first: kept
        while let Ok(done) = self.done.try_recv() {
            match done {
                Done::Answer(k, a) => self.got(k, a),
                Done::Stop => return None,
            }
        }
        if let Some(a) = self.cached(key) {
            return Some(a);
        }
        let timed_out = Some(Err(LibraryError::Probe(ProbeError::TimedOut)));
        let gone = Some(Err(LibraryError::Probe(ProbeError::NoProbe)));
        if self.held.is_some() {
            log!("library: a probe is held (a share?): another can't start");
            return timed_out;
        }
        match self.ask.try_send((key, path.to_path_buf())) {
            Ok(()) => self.held = Some(key),
            Err(TrySendError::Full(_)) => return timed_out,
            Err(TrySendError::Disconnected(_)) => return gone,
        }
        let end = Instant::now() + self.within;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.done.recv_timeout(left) {
                Ok(Done::Answer(k, a)) => {
                    self.got(k, a.clone());
                    if k == key {
                        return Some(a);
                    }
                }
                Ok(Done::Stop) => return None,
                Err(RecvTimeoutError::Timeout) => {
                    log!("library: a probe took over {} s", self.within.as_secs());
                    return timed_out;
                }
                Err(RecvTimeoutError::Disconnected) => return gone,
            }
        }
    }

    /// The answer kept for `key`, made the latest asked.
    fn cached(&mut self, key: Key) -> Option<Answer> {
        let at = self.cache.iter().position(|(k, _)| *k == key)?;
        let entry = self.cache.remove(at);
        let a = entry.1.clone();
        self.cache.push(entry);
        Some(a)
    }

    /// The probe's answer for `key`: the probe free again, the answer kept.
    fn got(&mut self, key: Key, a: Answer) {
        if self.held == Some(key) {
            self.held = None;
        }
        self.keep(key, a);
    }

    /// Keeps an answer worth keeping (information, or not media), the file's older ones
    /// dropped.
    fn keep(&mut self, key: Key, a: Answer) {
        if !matches!(&a, Ok(_) | Err(LibraryError::Probe(ProbeError::NotMedia))) {
            return;
        }
        self.cache.retain(|(k, _)| k.0 != key.0);
        self.cache.push((key, a));
        let over = self.cache.len().saturating_sub(CACHED);
        self.cache.drain(..over);
    }
}

/// The API's answer to a probe of `path` (of `size` bytes).
fn answer_of(path: &Path, size: u64, facts: Result<FileFacts, ProbeFailure>) -> Answer {
    match facts {
        Ok(f) => Ok(Box::new(file_info(path, size, &f))),
        Err(e) => {
            let e = match e {
                ProbeFailure::NotFound => ProbeError::NotFound,
                ProbeFailure::Unreadable => ProbeError::Unreadable,
                ProbeFailure::NotMedia => ProbeError::NotMedia,
                ProbeFailure::NoProbe => ProbeError::NoProbe,
            };
            if e != ProbeError::NoProbe {
                log!("library: a probe failed: {e:?}");
            }
            Err(LibraryError::Probe(e))
        }
    }
}

/// A file's facts as the API has them.
pub(crate) fn file_info(path: &Path, size: u64, f: &FileFacts) -> FileInfo {
    let m = &f.media;
    let video = m.video.as_ref().map(|v| {
        let dolby_vision = v.dovi.map(|d| {
            let compatibility = (d % 100) as u8;
            DolbyVisionInfo {
                profile: u8::try_from(d / 100).unwrap_or(u8::MAX),
                level: f.dovi_level,
                compatibility,
                base: DolbyVisionInfo::base_of(compatibility),
            }
        });
        let nits = |r: tern_core::hdr::Rational| {
            (r.num > 0 && r.den > 0).then(|| (r.num / r.den).max(0) as u32)
        };
        VideoInfo {
            codec: v.codec.clone(),
            profile: f.video_profile.clone(),
            width: v.width,
            height: v.height,
            frame_rate: v
                .rate
                .is_known()
                .then(|| api_status::Rational::new(u64::from(v.rate.num), u64::from(v.rate.den)))
                .flatten(),
            bit_depth: v.bit_depth,
            dynamic: conv::dynamic(v.dynamic),
            dolby_vision,
            hdr10_plus: f.hdr10_plus,
            max_luminance: v
                .mastering
                .filter(|md| md.has_luminance)
                .and_then(|md| nits(md.max_luminance)),
            max_cll: v.light.map(|l| l.max_cll).filter(|n| *n > 0),
            max_fall: v.light.map(|l| l.max_fall).filter(|n| *n > 0),
        }
    });
    let audio = m
        .audio
        .iter()
        .map(|s| AudioInfo {
            id: conv::track_id(s.index),
            codec: s.name.clone(),
            format: s.codec.map(conv::bitstream),
            atmos: s.atmos,
            dts_x: f.dts_x.contains(&s.index),
            channels: s.channels,
            layout: (s.channels > 0).then(|| conv::layout(pcm::source_layout_of(&s.layout()))),
            rate: (s.rate > 0).then_some(s.rate),
            language: s.language.clone(),
            language_code: language::canonical(&s.language),
            title: s.title.clone(),
            flags: api_tracks::TrackFlags {
                default: s.default,
                forced: false,
                hearing_impaired: s.hearing_impaired,
                visual_impaired: s.visual_impaired,
                commentary: s.is_commentary(),
                descriptions: s.is_descriptions(),
            },
        })
        .collect();
    let subtitles = m
        .subtitles
        .iter()
        .map(|s| SubtitleInfo {
            id: conv::track_id(s.index),
            codec: s.name.clone(),
            pictures: s.bitmap(),
            language: s.language.clone(),
            language_code: language::canonical(&s.language),
            title: s.title.clone(),
            flags: api_tracks::TrackFlags {
                default: s.default,
                forced: s.forced,
                hearing_impaired: s.hearing_impaired,
                visual_impaired: false,
                commentary: false,
                descriptions: false,
            },
        })
        .collect();
    FileInfo {
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        container: m.format.clone(),
        size,
        duration: u64::try_from(m.duration_us)
            .ok()
            .filter(|us| *us > 0)
            .map(Duration::from_micros),
        video,
        audio,
        subtitles,
    }
}

#[cfg(test)]
mod tests;
