// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The result lines: one line each, starting `gpu-spike: `, saying in words what was
//! measured, so the journal reads without the program's source. Statistics over a run's
//! frames: average, 99th percentile, extremes; missed flips from the flips' sequence numbers.

use std::io::{self, Write};

pub const PREFIX: &str = "gpu-spike:";
/// The longest line written (a GL info log can be long); cut at a char boundary.
const MAX_LINE: usize = 900;

/// `body` as one result line: the prefix, control characters (a shader log's newlines) as
/// spaces, runs of spaces as one, cut at `MAX_LINE`.
pub fn line(body: &str) -> String {
    let mut out = String::with_capacity(PREFIX.len() + 1 + body.len().min(MAX_LINE));
    out.push_str(PREFIX);
    out.push(' ');
    let mut space = false;
    for c in body.trim().chars() {
        let c = if c.is_control() { ' ' } else { c };
        if c == ' ' {
            if space {
                continue;
            }
            space = true;
        } else {
            space = false;
        }
        if out.len() + c.len_utf8() > MAX_LINE {
            out.push_str(" [cut]");
            break;
        }
        out.push(c);
    }
    out
}

pub fn failed(step: &str, reason: &str) -> String {
    line(&format!("FAILED {step}: {reason}"))
}

pub fn skipped(step: &str, reason: &str) -> String {
    line(&format!("SKIPPED {step}: {reason}"))
}

/// Writes a line to stdout (the journal); a closed stdout is ignored, never a panic.
pub fn emit(text: &str) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{text}");
    let _ = out.flush();
}

/// The same on stderr, which has its own lock: for the watchdog thread.
pub fn emit_err(text: &str) {
    let _ = writeln!(io::stderr().lock(), "{text}");
}

/// Values in milliseconds.
#[derive(Clone, Debug, Default)]
pub struct Samples(Vec<f64>);

impl Samples {
    pub fn push(&mut self, ms: f64) {
        if ms.is_finite() {
            self.0.push(ms);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn avg(&self) -> Option<f64> {
        (!self.0.is_empty()).then(|| self.0.iter().sum::<f64>() / self.0.len() as f64)
    }

    /// The nearest-rank percentile `p` (0-100]: the smallest value with at least p% of the
    /// values at or below it.
    pub fn percentile(&self, p: f64) -> Option<f64> {
        if self.0.is_empty() {
            return None;
        }
        let mut v = self.0.clone();
        v.sort_by(f64::total_cmp);
        let rank = ((p / 100.0) * v.len() as f64).ceil() as usize;
        v.get(rank.clamp(1, v.len()) - 1).copied()
    }

    pub fn min(&self) -> Option<f64> {
        self.0.iter().copied().min_by(f64::total_cmp)
    }

    pub fn max(&self) -> Option<f64> {
        self.0.iter().copied().max_by(f64::total_cmp)
    }
}

/// Vblanks skipped between consecutive flips: a flip one sequence number after the last is
/// on time; each number more is a refresh the display showed the old frame again.
pub fn missed_flips(seqs: &[u32]) -> u64 {
    seqs.windows(2)
        .map(|w| u64::from(w[1].wrapping_sub(w[0]).saturating_sub(1)))
        .sum()
}

pub fn ms_text(v: Option<f64>) -> String {
    match v {
        Some(v) => format!("{v:.2} ms"),
        None => "n/a".to_string(),
    }
}

/// How a run's frames were paced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaceKind {
    /// Shown on the display, one frame per flip, each committed once its fence signalled.
    Flipped,
    /// No display: aimed at the ticks of a clock of the display's (or 60 Hz) period.
    Clocked,
    /// One after another, as fast as the GPU goes (each waits for the last's fence).
    Free,
}

/// What a run measured. Frame 0 is apart (`first_*`): it pays for the shader variants V3D
/// compiles at the first draw and the buffers' first use.
#[derive(Clone, Debug)]
pub struct RunResult {
    pub name: String,
    pub pace: PaceKind,
    pub frames: usize,
    /// GPU time by timer query.
    pub gpu: Samples,
    /// Frames whose GPU time never came (no timer, or not ready in time).
    pub gpu_missing: usize,
    /// From the frame's submission (the flush with its fence) to the fence signalled.
    pub fence: Samples,
    /// Issuing the frame's GL calls, on the CPU.
    pub cpu: Samples,
    /// From the fence signalled to the vblank (or tick) the frame was aimed at; negative:
    /// late.
    pub slack: Samples,
    pub first_gpu: Option<f64>,
    pub first_fence: Option<f64>,
    pub first_cpu: Option<f64>,
    pub missed: u64,
    /// Between consecutive flips (flipped runs); not on the run's line unless asked
    /// ([`RunResult::note_flip_interval`]), so phase 1's lines stay as they were.
    pub flip_interval: Samples,
    /// V3D's busy time per frame from the kernel's fdinfo: (render, bin) in ms.
    pub busy: Option<(f64, f64)>,
    pub notes: Vec<String>,
    /// Why the run ended before its time, if it did.
    pub stopped: Option<String>,
}

impl RunResult {
    pub fn new(name: &str, pace: PaceKind) -> RunResult {
        RunResult {
            name: name.to_string(),
            pace,
            frames: 0,
            gpu: Samples::default(),
            gpu_missing: 0,
            fence: Samples::default(),
            cpu: Samples::default(),
            slack: Samples::default(),
            first_gpu: None,
            first_fence: None,
            first_cpu: None,
            missed: 0,
            flip_interval: Samples::default(),
            busy: None,
            notes: Vec::new(),
            stopped: None,
        }
    }

    /// Adds the flips' interval to the line's notes, against the mode's `period_ms`.
    pub fn note_flip_interval(&mut self, period_ms: f64) {
        let i = &self.flip_interval;
        self.notes.push(if i.is_empty() {
            format!("flip interval n/a (period {period_ms:.3} ms)")
        } else {
            format!(
                "flip interval {} avg, {} min, {} max (period {period_ms:.3} ms)",
                ms_text(i.avg()),
                ms_text(i.min()),
                ms_text(i.max()),
            )
        });
    }

    /// The run's result line.
    pub fn line(&self) -> String {
        let pace = match self.pace {
            PaceKind::Flipped => "flipped",
            PaceKind::Clocked => "clock-paced, not shown",
            PaceKind::Free => "free-running, not shown",
        };
        let mut s = format!(
            "{} ({pace}): gpu {} avg, {} p99",
            self.name,
            ms_text(self.gpu.avg()),
            ms_text(self.gpu.percentile(99.0)),
        );
        if self.gpu_missing > 0 {
            s += &format!(" ({} frames without a gpu time)", self.gpu_missing);
        }
        s += &format!(
            "; fence {} avg, {} p99; cpu {} avg",
            ms_text(self.fence.avg()),
            ms_text(self.fence.percentile(99.0)),
            ms_text(self.cpu.avg()),
        );
        if !self.slack.is_empty() {
            s += &format!(
                "; slack {} min, {} avg, {} late",
                ms_text(self.slack.min()),
                ms_text(self.slack.avg()),
                self.slack.0.iter().filter(|&&v| v < 0.0).count(),
            );
        }
        s += &format!("; {} frames", self.frames);
        match self.pace {
            PaceKind::Flipped => s += &format!(", {} missed flips", self.missed),
            PaceKind::Clocked => s += &format!(", {} missed ticks", self.missed),
            PaceKind::Free => {}
        }
        s += &format!(
            "; first frame gpu {}, fence {}, cpu {}",
            ms_text(self.first_gpu),
            ms_text(self.first_fence),
            ms_text(self.first_cpu),
        );
        if let Some((render, bin)) = self.busy {
            s += &format!("; v3d busy render {render:.2} ms, bin {bin:.2} ms per frame");
        }
        for n in &self.notes {
            s += "; ";
            s += n;
        }
        if let Some(why) = &self.stopped {
            s += &format!("; STOPPED: {why}");
        }
        line(&s)
    }
}

/// The glass runs' GPU times, for the line ranking them.
#[derive(Clone, Debug, Default)]
pub struct Ranking(Vec<(String, f64)>);

impl Ranking {
    /// A run's average GPU time under a short label; a run without one is left out.
    pub fn add(&mut self, label: &str, gpu_avg: Option<f64>) {
        if let Some(ms) = gpu_avg.filter(|v| v.is_finite()) {
            self.0.push((label.to_string(), ms));
        }
    }

    /// `glass ranking ...: a 4.49; b 10.81` (cheapest first; equal times in run order).
    pub fn line(&self) -> String {
        let mut v = self.0.clone();
        v.sort_by(|a, b| a.1.total_cmp(&b.1));
        let list: Vec<String> = v.iter().map(|(l, ms)| format!("{l} {ms:.2}")).collect();
        line(&format!(
            "glass ranking, gpu ms per frame (avg), cheapest first: {}",
            if list.is_empty() {
                "none ran".to_string()
            } else {
                list.join("; ")
            }
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_one_line_with_the_prefix() {
        assert_eq!(line("egl: ok"), "gpu-spike: egl: ok");
        assert_eq!(
            line("  link: 0:1(2): error\n0:3(4): error\t  x  "),
            "gpu-spike: link: 0:1(2): error 0:3(4): error x"
        );
        let long = "é".repeat(2000);
        let l = line(&long);
        assert!(l.len() <= MAX_LINE + " [cut]".len());
        assert!(l.ends_with("[cut]"));
        assert_eq!(
            failed("egl", "dlopen libEGL.so.1: not found"),
            "gpu-spike: FAILED egl: dlopen libEGL.so.1: not found"
        );
        assert_eq!(
            skipped("glass", "over the time budget"),
            "gpu-spike: SKIPPED glass: over the time budget"
        );
    }

    #[test]
    fn statistics() {
        let mut s = Samples::default();
        assert_eq!(s.avg(), None);
        assert_eq!(s.percentile(99.0), None);
        for v in 1..=100 {
            s.push(f64::from(v));
        }
        s.push(f64::NAN);
        assert_eq!(s.avg(), Some(50.5));
        assert_eq!(s.percentile(99.0), Some(99.0));
        assert_eq!(s.percentile(100.0), Some(100.0));
        assert_eq!(s.percentile(50.0), Some(50.0));
        assert_eq!(s.percentile(0.0), Some(1.0));
        assert_eq!(s.min(), Some(1.0));
        assert_eq!(s.max(), Some(100.0));
        assert_eq!(Samples::default().max(), None);
        let mut few = Samples::default();
        for v in [3.0, 1.0, 2.0] {
            few.push(v);
        }
        // with fewer than 100 values, p99 is the largest
        assert_eq!(few.percentile(99.0), Some(3.0));
    }

    #[test]
    fn the_ranking_puts_the_cheapest_first_on_one_line() {
        let mut r = Ranking::default();
        assert_eq!(
            r.line(),
            "gpu-spike: glass ranking, gpu ms per frame (avg), cheapest first: none ran"
        );
        r.add("16f 4p ui", Some(14.81));
        r.add("16f 4p still", Some(4.49));
        r.add("8 4p moving 1/4", None);
        r.add("8 4p ui", Some(10.81));
        r.add("8 1p ui", Some(10.81));
        assert_eq!(
            r.line(),
            "gpu-spike: glass ranking, gpu ms per frame (avg), cheapest first: 16f 4p still \
             4.49; 8 4p ui 10.81; 8 1p ui 10.81; 16f 4p ui 14.81"
        );
        // the 21 glass runs of phases 1 and 2a fit, even all with the longest label
        let mut all = Ranking::default();
        for i in 0..21 {
            all.add("16f 4p moving 1/4 2160p23.976", Some(100.0 + f64::from(i)));
        }
        assert!(!all.line().ends_with("[cut]"), "{}", all.line());
    }

    #[test]
    fn missed_flips_come_from_sequence_gaps() {
        assert_eq!(missed_flips(&[]), 0);
        assert_eq!(missed_flips(&[7]), 0);
        assert_eq!(missed_flips(&[1, 2, 3, 4]), 0);
        assert_eq!(missed_flips(&[1, 2, 4, 5, 8]), 3);
        // the counter wraps
        assert_eq!(missed_flips(&[u32::MAX - 1, u32::MAX, 0, 2]), 1);
        // a repeated number is no miss
        assert_eq!(missed_flips(&[5, 5, 6]), 0);
    }

    #[test]
    fn a_run_line_says_what_it_measured() {
        let mut r = RunResult::new("glass 1080p rgba16f 4 panels", PaceKind::Flipped);
        for v in [3.0, 3.5, 4.0] {
            r.gpu.push(v);
            r.fence.push(v + 0.5);
            r.cpu.push(0.25);
            r.slack.push(12.0);
        }
        r.slack.push(-1.0);
        r.frames = 4;
        r.missed = 1;
        r.first_gpu = Some(9.0);
        r.busy = Some((3.2, 0.4));
        r.notes.push("timer disjoint".to_string());
        assert_eq!(
            r.line(),
            "gpu-spike: glass 1080p rgba16f 4 panels (flipped): gpu 3.50 ms avg, 4.00 ms p99; \
             fence 4.00 ms avg, 4.50 ms p99; cpu 0.25 ms avg; slack -1.00 ms min, 8.75 ms avg, \
             1 late; 4 frames, 1 missed flips; first frame gpu 9.00 ms, fence n/a, cpu n/a; \
             v3d busy render 3.20 ms, bin 0.40 ms per frame; timer disjoint"
        );
        // the flip interval only when asked
        let mut shown = RunResult::new("ui scene in 3840x2160@60.000", PaceKind::Flipped);
        shown.note_flip_interval(16.667);
        for v in [16.6, 16.8, 16.7] {
            shown.flip_interval.push(v);
        }
        shown.note_flip_interval(16.667);
        assert_eq!(
            shown.notes,
            vec![
                "flip interval n/a (period 16.667 ms)".to_string(),
                "flip interval 16.70 ms avg, 16.60 ms min, 16.80 ms max (period 16.667 ms)"
                    .to_string()
            ]
        );
        assert!(!r.line().contains("flip interval"));
        let mut free = RunResult::new("raster", PaceKind::Free);
        free.gpu_missing = 2;
        free.stopped = Some("fence not signalled within 500 ms".to_string());
        assert_eq!(
            free.line(),
            "gpu-spike: raster (free-running, not shown): gpu n/a avg, n/a p99 (2 frames \
             without a gpu time); fence n/a avg, n/a p99; cpu n/a avg; 0 frames; first frame \
             gpu n/a, fence n/a, cpu n/a; STOPPED: fence not signalled within 500 ms"
        );
    }
}
