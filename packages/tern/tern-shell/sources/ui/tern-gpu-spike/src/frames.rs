// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A run: frames drawn one after another into the scanout buffers (three, in turn), each
//! with a GPU time query and a fence, and shown on the display only once its fence has
//! signalled, as ADR-0012 point 3 has the core do. Paced by the display's flips (a frame is
//! started when the last flip is reported, its motion timed for the next vblank, and must
//! be ready before it), by a clock of the same period when there is no display, or not at
//! all (one after another, for the raster and readback steps).
//!
//! Every wait has a deadline: a fence 500 ms, a flip four refresh periods and 100 ms, the run
//! its seconds and the program's budget.

use std::os::fd::AsFd;
use std::thread;
use std::time::Duration;

use crate::clock::{self, Clock, Deadline, NS_PER_MS, NS_PER_S};
use crate::kms::Kms;
use crate::procinfo;
use crate::report::{self, PaceKind, RunResult};
use crate::sys::egl::Display;
use crate::sys::gl::{Framebuffer, Gl, Query};
use crate::sys::os;

const FENCE_WAIT_NS: u64 = 500 * NS_PER_MS;
/// A frame's GPU time is looked for until its query is reused, then at the run's end for
/// this long.
const QUERY_GRACE_MS: u64 = 200;
/// Query objects in turn: a result is read this many frames later at the latest.
pub const QUERIES: usize = 4;

/// Where frames go: a framebuffer, and the KMS framebuffer of the same buffer if it can be
/// shown.
pub struct Slot<'a> {
    pub fbo: &'a Framebuffer,
    pub fb: Option<u32>,
}

/// How a run is paced.
#[derive(Clone, Copy, Debug)]
pub enum Pace {
    Flips,
    Clock { period_ns: u64 },
    Free,
}

/// What every run uses.
pub struct Rig<'a> {
    pub clock: &'a dyn Clock,
    pub display: &'a Display,
    pub gl: &'a Gl,
    pub queries: &'a [Query],
    pub kms: Option<&'a mut Kms>,
}

/// How long a run lasts.
pub struct Limits {
    pub seconds: f64,
    pub max_frames: usize,
    pub deadline: Deadline,
}

/// Waits for `fd` to be readable (a fence signalled), up to `deadline`.
fn wait_fence(
    fence: &std::os::fd::OwnedFd,
    clock: &dyn Clock,
    deadline: Deadline,
) -> Result<(), String> {
    loop {
        match os::poll_readable(fence.as_fd(), deadline.poll_ms(clock)) {
            Ok(true) => return Ok(()),
            Ok(false) if deadline.passed(clock) => {
                return Err(format!(
                    "fence not signalled within {} ms",
                    FENCE_WAIT_NS / NS_PER_MS
                ));
            }
            Ok(false) => {}
            Err(e) => return Err(format!("poll on the fence: {e}")),
        }
    }
}

/// Runs frames of `draw` (given the target and the time in seconds its frame is aimed at)
/// into `slots` in turn, as `pace` says, within `limits`.
pub fn run(
    rig: &mut Rig<'_>,
    name: &str,
    pace: Pace,
    slots: &[Slot<'_>],
    limits: &Limits,
    draw: &mut dyn FnMut(&Framebuffer, f64),
) -> RunResult {
    let kind = match pace {
        Pace::Flips => PaceKind::Flipped,
        Pace::Clock { .. } => PaceKind::Clocked,
        Pace::Free => PaceKind::Free,
    };
    let mut r = RunResult::new(name, kind);
    if slots.is_empty() {
        r.stopped = Some("no target".to_string());
        return r;
    }
    let clock = rig.clock;
    let period = match pace {
        Pace::Flips => rig
            .kms
            .as_ref()
            .and_then(|k| k.output.as_ref())
            .map_or(0, |o| o.period_ns),
        Pace::Clock { period_ns } => period_ns,
        Pace::Free => 0,
    };
    let start = clock.now_ns();
    let seconds = (limits.seconds.max(0.0) * NS_PER_S as f64) as u64;
    let end = Deadline::at(start.saturating_add(seconds)).earlier(limits.deadline);
    let busy0 = procinfo::v3d_clients();
    let mut seqs = Vec::new();
    let mut last_flip = None;
    let mut tick = start;
    // the frame whose time each query holds
    let mut pending: Vec<Option<usize>> = vec![None; rig.queries.len()];
    let mut gpu: Vec<Option<f64>> = Vec::new();
    rig.gl.take_error();
    rig.gl.timer_disjoint();

    let mut frame = 0;
    while frame < limits.max_frames && !end.passed(clock) {
        let now = clock.now_ns();
        let aim = match (pace, last_flip) {
            (Pace::Flips, Some(f)) => f + period,
            (Pace::Flips, None) => now + period,
            (Pace::Clock { .. }, _) => tick + period,
            (Pace::Free, _) => now,
        };
        let slot = &slots[frame % slots.len()];
        let query = if rig.queries.is_empty() {
            None
        } else {
            let k = frame % rig.queries.len();
            if let Some(old) = pending[k].take() {
                gpu_result(&rig.queries[k], old, &mut gpu);
            }
            Some(k)
        };

        let c0 = clock.now_ns();
        if let Some(k) = query {
            rig.queries[k].begin();
        }
        draw(slot.fbo, aim.saturating_sub(start) as f64 / NS_PER_S as f64);
        if let Some(k) = query {
            rig.queries[k].end();
            pending[k] = Some(frame);
        }
        let fence = match rig.display.fence(rig.gl) {
            Ok(f) => f,
            Err(e) => {
                r.stopped = Some(e);
                break;
            }
        };
        let c1 = clock.now_ns();
        if let Err(e) = wait_fence(&fence, clock, Deadline::at(c1 + FENCE_WAIT_NS)) {
            r.stopped = Some(e);
            break;
        }
        drop(fence);
        let ready = clock.now_ns();
        let (cpu, waited) = (clock::ms(c1 - c0), clock::ms(ready - c1));
        if frame == 0 {
            r.first_cpu = Some(cpu);
            r.first_fence = Some(waited);
        } else {
            r.cpu.push(cpu);
            r.fence.push(waited);
        }

        match pace {
            Pace::Flips => {
                if let Some(f) = last_flip {
                    r.slack.push(clock::signed_ms(f + period, ready));
                }
                let shown = match (rig.kms.as_deref_mut(), slot.fb) {
                    (Some(kms), Some(fb)) => kms
                        .show(fb, (slot.fbo.width, slot.fbo.height), clock)
                        .and_then(|()| {
                            let wait = 4 * period + 100 * NS_PER_MS;
                            kms.wait_flip(clock, Deadline::at(clock.now_ns() + wait))
                        }),
                    (None, _) | (_, None) => Err("nothing to show the frame on".to_string()),
                };
                match shown {
                    Ok(f) => {
                        seqs.push(f.seq);
                        if let Some(prev) = last_flip {
                            r.flip_interval
                                .push(clock::ms(f.time_ns.saturating_sub(prev)));
                        }
                        last_flip = Some(f.time_ns);
                    }
                    Err(e) => {
                        r.stopped = Some(format!("display: {e}"));
                        frame += 1;
                        break;
                    }
                }
            }
            Pace::Clock { period_ns } => {
                r.slack.push(clock::signed_ms(tick + period_ns, ready));
                let (next, missed) = clock::next_tick(tick, period_ns, ready);
                r.missed += missed;
                tick = next;
                let now = clock.now_ns();
                if next > now {
                    thread::sleep(Duration::from_nanos(next - now));
                }
            }
            Pace::Free => {}
        }
        frame += 1;
    }
    r.frames = frame;

    // the GPU times still to come
    let grace = Deadline::after_ms(clock, QUERY_GRACE_MS);
    while pending.iter().any(Option::is_some) && !grace.passed(clock) {
        for (k, p) in pending.iter_mut().enumerate() {
            if let Some(f) = *p
                && let Some(ns) = rig.queries[k].result_ns()
            {
                put(&mut gpu, f, clock::ms(ns));
                *p = None;
            }
        }
        thread::sleep(Duration::from_millis(2));
    }
    // frame 0 apart; a frame with no time (no timer, or none in time) counts as missing
    for i in 0..r.frames {
        let g = gpu.get(i).copied().flatten();
        if i == 0 {
            r.first_gpu = g;
        } else if let Some(v) = g {
            r.gpu.push(v);
        } else {
            r.gpu_missing += 1;
        }
    }
    if matches!(pace, Pace::Flips) {
        r.missed = report::missed_flips(&seqs);
    }
    if r.frames > 0 {
        let busy1 = procinfo::v3d_clients();
        let delta =
            |q: &str| procinfo::engine_ns(&busy1, q).saturating_sub(procinfo::engine_ns(&busy0, q));
        if !busy1.is_empty() {
            let n = r.frames as f64;
            r.busy = Some((clock::ms(delta("render")) / n, clock::ms(delta("bin")) / n));
        }
    }
    if let Some(e) = rig.gl.take_error() {
        r.notes.push(format!("GL error {e:#06x}"));
    }
    if rig.gl.timer_disjoint() {
        r.notes
            .push("gpu timer disjoint: its times are suspect".to_string());
    }
    r
}

/// Records query `q`'s result for `frame` if it is there (else the frame has none).
fn gpu_result(q: &Query, frame: usize, gpu: &mut Vec<Option<f64>>) {
    if let Some(ns) = q.result_ns() {
        put(gpu, frame, clock::ms(ns));
    }
}

fn put(gpu: &mut Vec<Option<f64>>, frame: usize, ms: f64) {
    if gpu.len() <= frame {
        gpu.resize(frame + 1, None);
    }
    gpu[frame] = Some(ms);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_times_land_on_their_frames() {
        let mut g = Vec::new();
        put(&mut g, 2, 3.0);
        assert_eq!(g, vec![None, None, Some(3.0)]);
        put(&mut g, 0, 1.0);
        assert_eq!(g, vec![Some(1.0), None, Some(3.0)]);
    }
}
