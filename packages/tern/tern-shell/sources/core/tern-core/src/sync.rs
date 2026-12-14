// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Frame scheduling against a clock: which decoded frame goes on the next refresh.
//!
//! Times are microseconds. "Mono" times are on `CLOCK_MONOTONIC`, which DRM's flip events and
//! ALSA's status timestamps both use; "media" times are on the stream's timeline.
//!
//! With passthrough audio the sound can't be resampled, so the audio is the master clock and
//! the video follows it: one frame per refresh when the mode matches the frame rate, and when
//! the smoothed error between a frame's time and the clock grows past half a frame, one frame
//! is dropped (video behind) or shown one more refresh (video ahead). A correction moves the
//! error by a whole frame, so one made at the threshold lands on the other threshold: the
//! opposite correction waits for the error to go a quarter of a frame further
//! ([`SchedulerConfig::hysteresis_us`]), and jitter around the threshold can't flip one into
//! the other. The price: when the drift turns after a correction, an error up to three
//! quarters of a frame (31.3 ms at 23.976) stays uncorrected, the sound late after a drop and
//! early after a repeat, inside the usual lip-sync tolerance. Where the clock starts again (a
//! start, a resume, a seek) it is placed so that frames fall due on vblanks ([`VblankGrid`]),
//! as far from either threshold as they can be.

use std::collections::VecDeque;

/// Where the audio stands at one moment, from `snd_pcm_status`: the media time at the end of
/// what has been written, the frames written but not yet played, and when that was measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioClockSnapshot {
    pub written_end_us: i64,
    pub delay_frames: i64,
    pub rate: u32,
    pub tstamp_us: i64,
}

impl AudioClockSnapshot {
    /// The media time being played at `mono_us`.
    pub fn media_time_at(&self, mono_us: i64) -> i64 {
        let rate = i64::from(self.rate.max(1));
        self.written_end_us - self.delay_frames * 1_000_000 / rate + (mono_us - self.tstamp_us)
    }
}

/// The clock the presenter follows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaybackClock {
    /// Not started (opening, settling, prefilling): the first frame waits on screen.
    #[default]
    Stopped,
    /// The audio output drives the clock.
    Audio(AudioClockSnapshot),
    /// Running on the monotonic clock from a media time at a mono time (no audio, or after
    /// the audio ended).
    Free { media_us: i64, mono_us: i64 },
    /// Frozen at a media time.
    Paused { media_us: i64 },
}

impl PlaybackClock {
    /// The media time at `mono_us` while the clock runs; `None` when it doesn't.
    pub fn media_time_at(&self, mono_us: i64) -> Option<i64> {
        match self {
            PlaybackClock::Stopped | PlaybackClock::Paused { .. } => None,
            PlaybackClock::Audio(a) => Some(a.media_time_at(mono_us)),
            PlaybackClock::Free {
                media_us,
                mono_us: at,
            } => Some(media_us + (mono_us - at)),
        }
    }

    /// The position to report at `mono_us`, frozen when paused.
    pub fn position_at(&self, mono_us: i64) -> Option<i64> {
        match self {
            PlaybackClock::Paused { media_us } => Some(*media_us),
            other => other.media_time_at(mono_us),
        }
    }

    /// This clock frozen at `mono_us`.
    pub fn paused_at(&self, mono_us: i64) -> PlaybackClock {
        match self.position_at(mono_us) {
            Some(media_us) => PlaybackClock::Paused { media_us },
            None => *self,
        }
    }

    /// This clock carried on from `mono_us` without its source (the audio ended).
    pub fn free_from(&self, mono_us: i64) -> PlaybackClock {
        match self.position_at(mono_us) {
            Some(media_us) => PlaybackClock::Free { media_us, mono_us },
            None => *self,
        }
    }
}

/// Zero frames to write before the first burst so that the audio's timeline starts at the
/// first video frame: `(audio_start - video_start)` at `rate`, at most `max_us`. Zero when
/// the audio starts first (its early packets are dropped instead, see [`audio_packet_wanted`]).
pub fn audio_lead_in_frames(
    audio_start_us: i64,
    video_start_us: i64,
    rate: u32,
    max_us: i64,
) -> u64 {
    let gap = (audio_start_us - video_start_us).clamp(0, max_us.max(0));
    (gap as u128 * u128::from(rate) / 1_000_000) as u64
}

/// Whether an audio packet at `pts_us` lasting `duration_us` is kept when playback starts at
/// `start_us`: packets that end at or before the start are dropped, whole (a bitstream can't
/// be cut).
pub fn audio_packet_wanted(pts_us: i64, duration_us: i64, start_us: i64) -> bool {
    pts_us + duration_us.max(0) > start_us
}

/// How the scheduler works for one file on one mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SchedulerConfig {
    /// One frame of the content.
    pub frame_us: i64,
    /// One refresh of the display.
    pub refresh_us: i64,
    /// Refreshes per frame when the mode matches the content; `None` when it doesn't, and
    /// frames are picked by time alone.
    pub cadence: Option<u32>,
    /// Frames the error is averaged over.
    pub window: usize,
    /// The smoothed error that triggers a correction.
    pub threshold_us: i64,
    /// An error beyond which the scheduler jumps (drops all late frames, or waits) instead of
    /// correcting one frame at a time.
    pub resync_us: i64,
    /// How much further than where the last correction left the error (`frame - threshold`,
    /// or `threshold` if that is more) the smoothed error must go for a correction the other
    /// way (a repeat after a drop, a drop after a repeat). Without it the next jitter past
    /// the other threshold undoes the correction, and the two alternate for as long as the
    /// clock sits there (seen on the Pi: 38 pairs in 95 s at -20.8 ms against 20.9 ms). An
    /// error up to that much (3/4 of a frame by default: 31.3 ms at 23.976) can stay after a
    /// correction when the drift turns: the sound late after a drop, early after a repeat.
    pub hysteresis_us: i64,
}

impl SchedulerConfig {
    /// The brief's values: averaged over 30 frames, corrected at half a frame (a quarter
    /// frame more against the last correction), jumps beyond 250 ms or three frames. A mode
    /// within 0.3 % of a whole multiple of the frame rate that the mode choice didn't call a
    /// match (23.976 fps on 24 Hz, 59.94 on 60) gets that cadence too: its drift is corrected
    /// one frame at a time, as the arithmetic requires, instead of by picking frames by time
    /// at a boundary that the clock's jitter crosses both ways.
    pub fn new(frame_us: i64, refresh_us: i64, cadence: Option<u32>) -> Self {
        let frame_us = frame_us.max(1);
        let refresh_us = refresh_us.max(1);
        Self {
            frame_us,
            refresh_us,
            cadence: cadence.or_else(|| near_cadence(frame_us, refresh_us)),
            window: 30,
            threshold_us: frame_us / 2,
            resync_us: (3 * frame_us).max(250_000),
            hysteresis_us: frame_us / 4,
        }
    }
}

/// The whole number of refreshes (1 to 4) a frame lasts within 0.3 %, if any: close enough
/// that the error drifts less than 0.15 ms a frame and the 30-frame average follows it.
pub fn near_cadence(frame_us: i64, refresh_us: i64) -> Option<u32> {
    (1..=4u32).find(|&n| {
        let whole = refresh_us * i64::from(n);
        (frame_us - whole).abs() * 1000 <= 3 * whole
    })
}

/// The display's refreshes as the presenter last saw them: a vblank's time and the period
/// (`CLOCK_MONOTONIC` µs). A clock that starts or restarts is placed on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VblankGrid {
    pub at_us: i64,
    pub period_us: i64,
}

impl VblankGrid {
    /// How long (`0..period`) a clock that reads `media_us` at `mono_us`, and runs from there,
    /// must be held back so that at every vblank it reads `frame_us` plus a whole number of
    /// periods: the frames of that grid fall due exactly on vblanks, as far as they can be
    /// from the half refresh where the frame before or after is as near. `frame_us` is a
    /// frame near `media_us` (the one on screen): the period is whole µs, real frames a
    /// fraction longer, so a frame hours away would place the clock off by that much.
    pub fn wait_for(&self, mono_us: i64, media_us: i64, frame_us: i64) -> i64 {
        let r = self.period_us.max(1);
        (media_us - frame_us + self.at_us - mono_us).rem_euclid(r)
    }

    /// The same as the nearest shift of the clock's reading, at most half a period: positive
    /// moves it ahead, negative holds it back.
    pub fn shift_for(&self, mono_us: i64, media_us: i64, frame_us: i64) -> i64 {
        let r = self.period_us.max(1);
        let w = self.wait_for(mono_us, media_us, frame_us);
        if w * 2 > r { r - w } else { -w }
    }
}

/// Why the frame on screen stays for one more refresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeepReason {
    /// Its cadence isn't done (a 2x mode shows each frame twice).
    Cadence,
    /// The clock isn't running (start, settle, pause).
    NoClock,
    /// No decoded frame is ready.
    Empty,
    /// The next frame is not due yet.
    Early,
    /// Video ahead of the clock: one refresh more to let the clock catch up.
    Correction,
}

/// Which way a correction went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Correction {
    Drop,
    Repeat,
}

/// What to do on the next refresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Show the queued frame at index `skip`; the `skip` frames before it are dropped.
    Show { skip: usize },
    /// Keep the frame on screen.
    Keep(KeepReason),
}

/// What the scheduler counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SyncCounters {
    pub shown: u64,
    /// Frames dropped to catch up, one at a time.
    pub dropped: u64,
    /// Frames dropped in a jump (after a stall, or when far behind).
    pub dropped_resync: u64,
    /// Refreshes a frame stayed beyond its cadence.
    pub repeated: u64,
}

/// Picks the frame for each refresh. Pure: the presenter passes the clock's media time at
/// the refresh being prepared and the times of the queued frames.
#[derive(Clone, Debug)]
pub struct Scheduler {
    cfg: SchedulerConfig,
    errors: VecDeque<i64>,
    sum: i64,
    on_screen: bool,
    refreshes_on_screen: u32,
    last_error_us: Option<i64>,
    /// `on_screen` and `refreshes_on_screen` before the last `Show`, for [`Scheduler::not_shown`].
    before_show: (bool, u32),
    /// The last correction since the history was last forgotten: the other way needs
    /// [`SchedulerConfig::hysteresis_us`] more.
    last_correction: Option<Correction>,
    /// The clock ran at the last decision.
    had_clock: bool,
    /// The next decision with a clock picks the frame due by time ([`Scheduler::reset`]).
    aligning: bool,
    pub counters: SyncCounters,
}

impl Scheduler {
    pub fn new(cfg: SchedulerConfig) -> Self {
        Self {
            cfg,
            errors: VecDeque::with_capacity(cfg.window.max(1)),
            sum: 0,
            on_screen: false,
            refreshes_on_screen: 0,
            last_error_us: None,
            before_show: (false, 0),
            last_correction: None,
            had_clock: false,
            aligning: false,
            counters: SyncCounters::default(),
        }
    }

    pub fn config(&self) -> &SchedulerConfig {
        &self.cfg
    }

    /// Forgets the error history and the last correction (after a seek, a pause, a clock
    /// change); the frame on screen and the counters stay.
    pub fn reset(&mut self) {
        self.errors.clear();
        self.sum = 0;
        self.last_correction = None;
        self.aligning = true;
    }

    /// Forgets the frame on screen too: the next decision shows a frame whatever the clock.
    pub fn restart(&mut self) {
        self.reset();
        self.on_screen = false;
        self.refreshes_on_screen = 0;
        self.last_error_us = None;
    }

    /// The error of the last frame shown: its time minus the clock's at its refresh
    /// (positive: video ahead).
    pub fn last_error_us(&self) -> Option<i64> {
        self.last_error_us
    }

    /// The error averaged over the window.
    pub fn smoothed_error_us(&self) -> Option<i64> {
        if self.errors.is_empty() {
            None
        } else {
            Some(self.sum / self.errors.len() as i64)
        }
    }

    fn push_error(&mut self, e: i64) {
        if self.errors.len() >= self.cfg.window.max(1)
            && let Some(old) = self.errors.pop_front()
        {
            self.sum -= old;
        }
        self.errors.push_back(e);
        self.sum += e;
    }

    fn shift_errors(&mut self, by: i64) {
        for e in self.errors.iter_mut() {
            *e += by;
        }
        self.sum += by * self.errors.len() as i64;
    }

    /// A frame went up without a decision (with the modeset, or a seek's first frame): the
    /// next one waits for its time instead of going up at the next refresh.
    pub fn shown_outside(&mut self) {
        self.on_screen = true;
        self.refreshes_on_screen = 1;
    }

    /// The frame the last `Show` chose didn't go up (the display was busy) and comes back
    /// at the front of the queue: it isn't counted, and the frame on screen stays a refresh
    /// longer. Frames that `Show` skipped stay dropped.
    pub fn not_shown(&mut self) {
        self.counters.shown = self.counters.shown.saturating_sub(1);
        let (on_screen, refreshes) = self.before_show;
        self.on_screen = on_screen;
        self.refreshes_on_screen = refreshes.saturating_add(1);
    }

    fn show(&mut self, skip: usize, error: Option<i64>) -> Decision {
        self.before_show = (self.on_screen, self.refreshes_on_screen);
        self.on_screen = true;
        self.refreshes_on_screen = 1;
        self.counters.shown += 1;
        if let Some(e) = error {
            self.push_error(e);
            self.last_error_us = Some(e);
        }
        Decision::Show { skip }
    }

    fn keep(&mut self, reason: KeepReason) -> Decision {
        self.refreshes_on_screen = self.refreshes_on_screen.saturating_add(1);
        Decision::Keep(reason)
    }

    /// The most refreshes one frame should stay on screen.
    fn max_refreshes(&self) -> u32 {
        match self.cfg.cadence {
            Some(n) => n.max(1),
            None => {
                let f = self.cfg.frame_us;
                let r = self.cfg.refresh_us;
                ((f + r - 1) / r).max(1) as u32
            }
        }
    }

    /// Decides the next refresh. `clock_us` is the clock's media time at that refresh (`None`
    /// when it doesn't run); `queue` the media times of the decoded frames waiting, in order.
    pub fn decide(&mut self, clock_us: Option<i64>, queue: &[i64]) -> Decision {
        if !self.on_screen {
            if queue.is_empty() {
                return Decision::Keep(KeepReason::Empty);
            }
            let e = clock_us.map(|m| queue[0] - m);
            self.had_clock = clock_us.is_some();
            return self.show(0, e);
        }
        let Some(m) = clock_us else {
            self.had_clock = false;
            return self.keep(KeepReason::NoClock);
        };
        if !self.had_clock {
            // the clock (re)starts (a start, a resume, a refill): what was measured against
            // it before, and the last correction, say nothing about where it is now
            self.had_clock = true;
            self.reset();
        }
        if queue.is_empty() {
            if self.refreshes_on_screen >= self.max_refreshes() {
                self.counters.repeated += 1;
            }
            return self.keep(KeepReason::Empty);
        }
        let half_refresh = self.cfg.refresh_us / 2;
        let e0 = queue[0] - m;

        if e0 < -self.cfg.resync_us {
            // far behind: show the latest frame that is due and drop the ones before it
            let due = queue.iter().take_while(|&&p| p <= m + half_refresh).count();
            let idx = due.saturating_sub(1);
            self.counters.dropped_resync += idx as u64;
            self.reset();
            self.aligning = false;
            return self.show(idx, Some(queue[idx] - m));
        }
        if e0 > self.cfg.resync_us {
            // the clock hasn't reached the next frame (audio starting later, a gap)
            return self.keep(KeepReason::Early);
        }
        if self.aligning {
            // the first decision on a clock that (re)started: the frame due at this refresh,
            // whatever the one on screen was. Stepping on one frame a refresh from the frame
            // shown before would keep whatever offset the restart left, up to a frame, until
            // a correction many frames later.
            let due = queue.iter().take_while(|&&p| p <= m + half_refresh).count();
            if due == 0 {
                return self.keep(KeepReason::Early);
            }
            self.aligning = false;
            let idx = due - 1;
            self.counters.dropped_resync += idx as u64;
            return self.show(idx, Some(queue[idx] - m));
        }

        match self.cfg.cadence {
            Some(n) => {
                if self.refreshes_on_screen < n.max(1) {
                    return self.keep(KeepReason::Cadence);
                }
                let samples = self.errors.len();
                if samples >= self.cfg.window.max(2) / 2 {
                    let avg = (self.sum + e0) / (samples as i64 + 1);
                    let threshold = |against: Correction| {
                        let t = self.cfg.threshold_us;
                        if self.last_correction == Some(against) {
                            // past where the last correction left the error, whatever the
                            // threshold (`TERN_SYNC_THRESHOLD_PCT` may set it under half)
                            t.max(self.cfg.frame_us - t) + self.cfg.hysteresis_us.max(0)
                        } else {
                            t
                        }
                    };
                    if avg > threshold(Correction::Drop) {
                        self.counters.repeated += 1;
                        self.last_correction = Some(Correction::Repeat);
                        self.shift_errors(-self.cfg.refresh_us);
                        return self.keep(KeepReason::Correction);
                    }
                    if avg < -threshold(Correction::Repeat) && queue.len() >= 2 {
                        self.counters.dropped += 1;
                        self.last_correction = Some(Correction::Drop);
                        self.shift_errors(self.cfg.frame_us);
                        return self.show(1, Some(queue[1] - m));
                    }
                }
                self.show(0, Some(e0))
            }
            None => {
                let due = queue.iter().take_while(|&&p| p <= m + half_refresh).count();
                if due == 0 {
                    if self.refreshes_on_screen >= self.max_refreshes() {
                        self.counters.repeated += 1;
                    }
                    return self.keep(KeepReason::Early);
                }
                let idx = due - 1;
                self.counters.dropped += idx as u64;
                self.show(idx, Some(queue[idx] - m))
            }
        }
    }
}

/// Counts refreshes missed between page-flip events, from their vblank sequence numbers.
#[derive(Clone, Debug, Default)]
pub struct FlipTracker {
    last_seq: Option<u32>,
    last_time_us: Option<i64>,
    armed: bool,
    period_sum_us: i64,
    period_count: i64,
    /// Commits that landed one or more refreshes after the one they were made for.
    pub late: u64,
}

impl FlipTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// A commit or vblank request was made right after the last event, for the next refresh.
    pub fn arm(&mut self) {
        self.armed = true;
    }

    /// Forgets the last event (after a pause in requests, a modeset).
    pub fn reset(&mut self) {
        self.last_seq = None;
        self.last_time_us = None;
        self.armed = false;
    }

    /// An event for vblank `seq` at `time_us`; `carried_frame` when it completed a commit with
    /// a new frame. Returns the refreshes missed before it (0 when on time).
    pub fn on_event(&mut self, seq: u32, time_us: i64, carried_frame: bool) -> u32 {
        let mut missed = 0;
        if let (Some(prev), Some(prev_t)) = (self.last_seq, self.last_time_us) {
            let step = seq.wrapping_sub(prev);
            if self.armed && (2..1000).contains(&step) {
                missed = step - 1;
                if carried_frame {
                    self.late += u64::from(missed);
                }
            }
            if step == 1 && time_us > prev_t {
                self.period_sum_us += time_us - prev_t;
                self.period_count += 1;
            }
        }
        self.last_seq = Some(seq);
        self.last_time_us = Some(time_us);
        self.armed = false;
        missed
    }

    /// The refresh period measured from consecutive events, when there were any.
    pub fn measured_period_us(&self) -> Option<i64> {
        (self.period_count > 0).then(|| self.period_sum_us / self.period_count)
    }

    pub fn last_time_us(&self) -> Option<i64> {
        self.last_time_us
    }
}

#[cfg(test)]
mod replay;

#[cfg(test)]
mod tests {
    use super::*;

    const F23976: i64 = 41708; // 1001000/24 rounded

    /// Plays `refreshes` refreshes of content at `frame_us` per frame on a display of
    /// `refresh_us`, against an audio clock running `ppm` fast relative to the display, with
    /// the clock `offset_us` ahead at the start. Returns the scheduler and the largest error
    /// of a shown frame after the first second.
    fn simulate(
        cfg: SchedulerConfig,
        refreshes: i64,
        ppm: i64,
        offset_us: i64,
    ) -> (Scheduler, i64) {
        let mut s = Scheduler::new(cfg);
        let mut next_pts = 0i64;
        let mut queue: VecDeque<i64> = VecDeque::new();
        let mut worst = 0i64;
        for n in 0..refreshes {
            while queue.len() < 4 {
                queue.push_back(next_pts);
                next_pts += cfg.frame_us;
            }
            let t = n * cfg.refresh_us;
            let clock = offset_us + t + t * ppm / 1_000_000;
            let q: Vec<i64> = queue.iter().copied().collect();
            if let Decision::Show { skip } = s.decide(Some(clock), &q) {
                for _ in 0..=skip {
                    queue.pop_front();
                }
                if t > 1_000_000 {
                    worst = worst.max(s.last_error_us().unwrap_or(0).abs());
                }
            }
        }
        (s, worst)
    }

    #[test]
    fn one_frame_per_refresh_when_the_clocks_agree() {
        let cfg = SchedulerConfig::new(F23976, F23976, Some(1));
        let (s, worst) = simulate(cfg, 24 * 600, 0, 0);
        assert_eq!(
            s.counters.dropped + s.counters.repeated + s.counters.dropped_resync,
            0
        );
        assert_eq!(s.counters.shown, 24 * 600);
        assert!(worst <= 1, "worst {worst}");
    }

    #[test]
    fn drift_is_corrected_one_frame_at_a_time() {
        // 100 ppm over 30 minutes is 180 ms: about four frames at 23.976
        let cfg = SchedulerConfig::new(F23976, F23976, Some(1));
        let refreshes = 30 * 60 * 24;
        let (s, worst) = simulate(cfg, refreshes, 100, 0);
        assert_eq!(s.counters.repeated, 0);
        assert!((3..=5).contains(&s.counters.dropped), "{:?}", s.counters);
        assert_eq!(s.counters.dropped_resync, 0);
        assert!(worst <= F23976 / 2 + F23976 / 10, "worst {worst}");
        // the other way: the audio slow, frames repeated
        let (s, _) = simulate(cfg, refreshes, -100, 0);
        assert!((3..=5).contains(&s.counters.repeated), "{:?}", s.counters);
        assert_eq!(s.counters.dropped, 0);
    }

    #[test]
    fn a_start_offset_is_absorbed() {
        // the audio starts 30 ms ahead (one AC3 burst): within half a frame at 24p after
        // a single drop at most
        let cfg = SchedulerConfig::new(F23976, F23976, Some(1));
        let (s, worst) = simulate(cfg, 24 * 60, 0, 30_000);
        assert!(s.counters.dropped <= 1, "{:?}", s.counters);
        assert!(worst <= F23976 / 2, "worst {worst}");
    }

    #[test]
    fn a_2x_mode_shows_each_frame_twice() {
        let cfg = SchedulerConfig::new(40_000, 20_000, Some(2));
        let (s, _) = simulate(cfg, 50 * 60, 0, 0);
        assert_eq!(s.counters.shown, 25 * 60);
        assert_eq!(s.counters.dropped + s.counters.repeated, 0);
    }

    #[test]
    fn no_match_picks_by_time() {
        // 23.976 on 60 Hz: 3:2-like cadence, no frame dropped, none counted as repeated
        let cfg = SchedulerConfig::new(F23976, 16_667, None);
        let (s, worst) = simulate(cfg, 60 * 60, 0, 0);
        assert_eq!(s.counters.dropped, 0);
        assert_eq!(s.counters.repeated, 0);
        let expected = 60 * 60 * 16_667 / F23976;
        assert!(
            (s.counters.shown as i64 - expected).abs() <= 2,
            "{}",
            s.counters.shown
        );
        assert!(worst <= 16_667 / 2 + 1, "worst {worst}");
        // 25 fps on 23.976 Hz: a frame is dropped about once a second
        let cfg = SchedulerConfig::new(40_000, F23976, None);
        let (s, _) = simulate(cfg, 24 * 60, 0, 0);
        assert!((50..=70).contains(&s.counters.dropped), "{:?}", s.counters);
    }

    #[test]
    fn late_frames_after_a_stall_are_dropped_in_one_jump() {
        let cfg = SchedulerConfig::new(F23976, F23976, Some(1));
        let mut s = Scheduler::new(cfg);
        let q: Vec<i64> = (0..10).map(|i| i * F23976).collect();
        assert_eq!(s.decide(Some(0), &q), Decision::Show { skip: 0 });
        // the presenter stalled for half a second: the clock is at 500 ms
        let d = s.decide(Some(500_000), &q[1..]);
        // frames 1..=11 would be due; the queue holds 1..=9, so the last one is shown
        assert_eq!(d, Decision::Show { skip: 8 });
        assert_eq!(s.counters.dropped_resync, 8);
        assert_eq!(s.counters.dropped, 0);
    }

    #[test]
    fn waits_when_the_clock_is_far_behind() {
        let cfg = SchedulerConfig::new(F23976, F23976, Some(1));
        let mut s = Scheduler::new(cfg);
        let q = [0, F23976, 2 * F23976];
        assert_eq!(s.decide(None, &q), Decision::Show { skip: 0 });
        // the audio starts a second later
        assert_eq!(
            s.decide(Some(-1_000_000), &q[1..]),
            Decision::Keep(KeepReason::Early)
        );
        assert_eq!(s.counters.repeated, 0);
    }

    #[test]
    fn no_clock_keeps_the_first_frame() {
        let cfg = SchedulerConfig::new(F23976, F23976, Some(1));
        let mut s = Scheduler::new(cfg);
        assert_eq!(s.decide(None, &[]), Decision::Keep(KeepReason::Empty));
        assert_eq!(s.decide(None, &[0, 1]), Decision::Show { skip: 0 });
        assert_eq!(s.decide(None, &[1]), Decision::Keep(KeepReason::NoClock));
        assert_eq!(s.counters.shown, 1);
    }

    #[test]
    fn an_empty_queue_counts_a_repeat_once_the_frame_is_due() {
        let cfg = SchedulerConfig::new(F23976, F23976, Some(1));
        let mut s = Scheduler::new(cfg);
        assert_eq!(s.decide(Some(0), &[0]), Decision::Show { skip: 0 });
        assert_eq!(
            s.decide(Some(F23976), &[]),
            Decision::Keep(KeepReason::Empty)
        );
        assert_eq!(s.counters.repeated, 1);
    }

    #[test]
    fn a_frame_the_display_refused_is_decided_again_and_counted_once() {
        let cfg = SchedulerConfig::new(F23976, F23976, Some(1));
        let mut s = Scheduler::new(cfg);
        assert_eq!(s.decide(Some(0), &[0]), Decision::Show { skip: 0 });
        assert_eq!(
            s.decide(Some(F23976), &[F23976]),
            Decision::Show { skip: 0 }
        );
        s.not_shown();
        // a refresh later the same frame is due and goes up
        assert_eq!(
            s.decide(Some(2 * F23976), &[F23976, 2 * F23976]),
            Decision::Show { skip: 0 }
        );
        assert_eq!(s.counters.shown, 2);
    }

    #[test]
    fn seek_restart_shows_the_new_first_frame() {
        let cfg = SchedulerConfig::new(F23976, F23976, Some(1));
        let mut s = Scheduler::new(cfg);
        assert_eq!(s.decide(Some(0), &[0]), Decision::Show { skip: 0 });
        s.restart();
        // after a seek to 600 s the clock is stopped until the audio is ready
        assert_eq!(s.decide(None, &[600_000_000]), Decision::Show { skip: 0 });
        assert_eq!(s.last_error_us(), None);
        assert_eq!(
            s.decide(Some(600_000_000 + F23976), &[600_000_000 + F23976]),
            Decision::Show { skip: 0 }
        );
        assert_eq!(s.counters.dropped + s.counters.dropped_resync, 0);
    }

    #[test]
    fn audio_clock_arithmetic() {
        // 10 s written, 9600 frames (50 ms at 192 kHz) still queued, measured at mono 5 s
        let a = AudioClockSnapshot {
            written_end_us: 10_000_000,
            delay_frames: 9600,
            rate: 192_000,
            tstamp_us: 5_000_000,
        };
        assert_eq!(a.media_time_at(5_000_000), 9_950_000);
        assert_eq!(a.media_time_at(5_020_000), 9_970_000);
        let c = PlaybackClock::Audio(a);
        assert_eq!(c.media_time_at(5_000_000), Some(9_950_000));
        let p = c.paused_at(5_010_000);
        assert_eq!(
            p,
            PlaybackClock::Paused {
                media_us: 9_960_000
            }
        );
        assert_eq!(p.media_time_at(6_000_000), None);
        assert_eq!(p.position_at(6_000_000), Some(9_960_000));
        let f = c.free_from(5_010_000);
        assert_eq!(f.media_time_at(5_110_000), Some(10_060_000));
        assert_eq!(PlaybackClock::Stopped.media_time_at(1), None);
        assert_eq!(PlaybackClock::Stopped.paused_at(1), PlaybackClock::Stopped);
    }

    #[test]
    fn audio_start_alignment() {
        // audio 21 ms after the video at 48 kHz: 1008 zero frames
        assert_eq!(audio_lead_in_frames(21_000, 0, 48_000, 2_000_000), 1008);
        assert_eq!(audio_lead_in_frames(0, 21_000, 48_000, 2_000_000), 0);
        assert_eq!(
            audio_lead_in_frames(10_000_000, 0, 48_000, 2_000_000),
            96_000
        );
        assert!(!audio_packet_wanted(0, 32_000, 32_000));
        assert!(audio_packet_wanted(1, 32_000, 32_000));
    }

    #[test]
    fn flip_tracker_counts_missed_refreshes() {
        let mut f = FlipTracker::new();
        assert_eq!(f.on_event(100, 1_000_000, true), 0);
        f.arm();
        assert_eq!(f.on_event(101, 1_041_708, true), 0);
        f.arm();
        assert_eq!(f.on_event(103, 1_125_124, true), 1);
        assert_eq!(f.late, 1);
        // a vblank request that missed is not a late frame
        f.arm();
        assert_eq!(f.on_event(105, 1_208_540, false), 1);
        assert_eq!(f.late, 1);
        // not armed (nothing was requested): no count
        assert_eq!(f.on_event(110, 1_417_080, true), 0);
        assert_eq!(f.measured_period_us(), Some(41_708));
        // the sequence wraps
        f.reset();
        f.on_event(u32::MAX, 0, true);
        f.arm();
        assert_eq!(f.on_event(0, 41_708, true), 0);
        assert_eq!(f.late, 1);
    }
}
