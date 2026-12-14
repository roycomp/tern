// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Phase 2a's runs, after phase 1's and in the same mode: the glass whose backdrop is
//! blurred every frame (4 panels over the moving pattern, phase 1's costliest case), made
//! cheaper three ways, and the 1080p frame scaled into a 4K mode.
//!
//! 1. The blur from a 1/2- and a 1/4-size copy of the backdrop (`blur::from_half`,
//!    `blur::from_quarter`: one downsample pass, then a chain spreading a point as far as
//!    phase 1's), in rgba16f and rgba8, beside phase 1's full chain in rgba8 (phase 1 ran it
//!    over the moving backdrop in rgba16f only).
//! 2. Phase 1's full chain only where the panels are: every pass scissored to the panels'
//!    regions plus a margin for the kernel and the refraction, its targets invalidated
//!    rather than cleared; 1 and 4 panels, rgba16f and rgba8.
//! 3. If the connector offers 3840x2160 at 60 Hz or at 23.976/24 Hz: that mode set (a
//!    TEST_ONLY commit first), the 1920x1080 buffers scaled into it by the plane, and the
//!    ui scene, the cheapest of (1) and the full chain in rgba8 run in it, each line with
//!    the flips' measured interval; then the mode before set again.
//!
//! The lines are phase 1's (`report::RunResult::line`); every glass run goes into the
//! ranking `main` writes at the end.

use std::rc::Rc;

use crate::blur::{self, Chain};
use crate::clock::Deadline;
use crate::frames::{Limits, Pace, Rig, Slot};
use crate::kms::{self, Switch};
use crate::render::{Glass, Renderer};
use crate::report::{Ranking, emit, failed, line, skipped};
use crate::scene;
use crate::sys::drm::ModeInfo;
use crate::sys::gl::{Gl, TexFormat};
use crate::{memory, run_noted, within_budget};

/// The 4K size the frame is scaled into.
const UHD: (u16, u16) = (3840, 2160);
/// The rates looked for (Hz) and how far off a mode's may be: 60 takes 59.94, 23.976
/// takes 24.
const RATES: [(f64, &str); 2] = [(60.0, "60 Hz"), (23.976, "23.976/24 Hz")];
const RATE_WITHIN_HZ: f64 = 0.1;

/// Where the blur chain starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// Phase 1's: the backdrop at 1080p.
    Full,
    Half,
    Quarter,
}

impl Start {
    pub fn chain(self) -> Chain {
        match self {
            Start::Full => blur::full(),
            Start::Half => blur::from_half(),
            Start::Quarter => blur::from_quarter(),
        }
    }

    /// For the ranking's labels: nothing, ` 1/2`, ` 1/4`.
    fn label(self) -> &'static str {
        match self {
            Start::Full => "",
            Start::Half => " 1/2",
            Start::Quarter => " 1/4",
        }
    }
}

/// `16f` or `8`, for the ranking's labels.
pub fn short_format(f: TexFormat) -> &'static str {
    match f {
        TexFormat::Rgba16f => "16f",
        TexFormat::Rgba8 => "8",
    }
}

/// A rate for a label: `60`, `59.94`, `23.976`.
pub fn short_hz(hz: f64) -> String {
    let s = format!("{hz:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The line's name of a run of 4 panels over the moving backdrop, blurred from `start`.
pub fn moving_name(f: TexFormat, start: Start) -> String {
    let f = f.name();
    let what = match start {
        Start::Full => {
            return format!(
                "glass 1080p {f}, 4 panels over a moving backdrop (a pattern standing in for \
                 video, redrawn and blurred every frame)"
            );
        }
        Start::Half => ("1/2", "down to 1/8 and up to 1/2".to_string()),
        Start::Quarter => (
            "1/4",
            format!(
                "down to 1/8 and up to 1/4 at a {} texel step",
                blur::QUARTER_UP_STEP
            ),
        ),
    };
    let s = blur::spread(&start.chain()).sigma_px;
    let base = blur::spread(&blur::full()).sigma_px;
    format!(
        "glass 1080p {f}, 4 panels over a moving backdrop, blur from a {k}-size copy (the \
         pattern redrawn every frame; one downsample pass to {k}, then {rest}; spread {s:.1} \
         px, the full chain's {base:.1} px)",
        k = what.0,
        rest = what.1,
    )
}

/// The line's name of a run with the blur only where `n` panels are.
pub fn region_name(f: TexFormat, n: usize, margin: u32) -> String {
    let rs = blur::regions(&scene::panels(n, 0.0), margin);
    format!(
        "glass 1080p {}, {n} panel{} over a moving backdrop, blur only where the panels are \
         (the full chain scissored to the panels and a {margin} px margin: {} region{}, {:.0}% \
         of the frame at the start; targets invalidated, not cleared)",
        f.name(),
        if n == 1 { "" } else { "s" },
        rs.len(),
        if rs.len() == 1 { "" } else { "s" },
        blur::coverage(&rs) * 100.0,
    )
}

/// What the runs share.
pub struct Runs<'r, 'a, 's> {
    pub rig: &'r mut Rig<'a>,
    pub pace: &'r mut Pace,
    pub slots: &'r [Slot<'s>],
    pub renderer: &'r mut Renderer,
    pub gl: &'r Rc<Gl>,
    pub seconds: f64,
    pub budget: Deadline,
    pub ranking: &'r mut Ranking,
}

/// The glass's targets in one format, or why not.
fn glass(gl: &Rc<Gl>, f: TexFormat) -> Option<Glass> {
    Glass::new(gl, f)
        .map_err(|e| emit(&failed(&format!("glass {}", f.name()), &e)))
        .ok()
}

impl Runs<'_, '_, '_> {
    fn limits(&self) -> Limits {
        Limits {
            seconds: self.seconds,
            max_frames: usize::MAX,
            deadline: self.budget,
        }
    }

    /// One run of `n` panels over the moving backdrop, blurred by `chain` (over `regions`
    /// of the panels' if given a margin); its average GPU time.
    fn moving(
        &mut self,
        name: &str,
        g: &Glass,
        chain: &Chain,
        n: usize,
        region_margin: Option<u32>,
        flip_period_ms: Option<f64>,
    ) -> Option<f64> {
        let limits = self.limits();
        let r = &mut *self.renderer;
        run_noted(
            self.rig,
            self.pace,
            name,
            self.slots,
            limits,
            flip_period_ms,
            &mut |dst, t| {
                r.pattern(g.backdrop(), t);
                match region_margin {
                    None => r.blur_chain(g, chain, None),
                    Some(m) => {
                        let rs = blur::regions(&scene::panels(n, t), m);
                        r.blur_chain(g, chain, Some(&rs));
                    }
                }
                r.composite_from(g, chain.out, dst, n, t);
            },
        )
    }

    /// Steps (1) to (3), as `smaller`, `region` and `four_k` say.
    pub fn run(&mut self, smaller: bool, region: bool, four_k: bool) {
        let clock = self.rig.clock;
        let mut g16 = if smaller || region {
            glass(self.gl, TexFormat::Rgba16f)
        } else {
            None
        };
        let g8 = if smaller || region || four_k {
            glass(self.gl, TexFormat::Rgba8)
        } else {
            None
        };
        // (1) the blur from a smaller backdrop; the cheapest of its four runs goes to 4K
        let mut cheapest: Option<(f64, TexFormat, Start)> = None;
        if smaller {
            for (f, g) in [(TexFormat::Rgba16f, &g16), (TexFormat::Rgba8, &g8)] {
                let Some(g) = g.as_ref() else {
                    continue;
                };
                let starts: &[Start] = match f {
                    TexFormat::Rgba8 => &[Start::Full, Start::Half, Start::Quarter],
                    TexFormat::Rgba16f => &[Start::Half, Start::Quarter],
                };
                for &start in starts {
                    let step = format!("smaller {}{}", f.name(), start.label());
                    if !within_budget(&step, clock, self.budget) {
                        continue;
                    }
                    let gpu = self.moving(&moving_name(f, start), g, &start.chain(), 4, None, None);
                    self.ranking.add(
                        &format!("{} 4p moving{}", short_format(f), start.label()),
                        gpu,
                    );
                    if let (Some(ms), Start::Half | Start::Quarter) = (gpu, start)
                        && cheapest.is_none_or(|c| ms < c.0)
                    {
                        cheapest = Some((ms, f, start));
                    }
                }
            }
        }
        // (2) the blur only where the panels are
        if region {
            let chain = blur::full();
            let margin = blur::margin(&chain);
            for (f, g) in [(TexFormat::Rgba16f, &g16), (TexFormat::Rgba8, &g8)] {
                let Some(g) = g.as_ref() else {
                    continue;
                };
                for n in [1, 4] {
                    if !within_budget(&format!("region {} {n}", f.name()), clock, self.budget) {
                        continue;
                    }
                    let gpu =
                        self.moving(&region_name(f, n, margin), g, &chain, n, Some(margin), None);
                    self.ranking
                        .add(&format!("{} {n}p regions", short_format(f)), gpu);
                }
            }
        }
        if smaller || region {
            memory("after the blur variants");
        }
        // (3) the frame scaled into a 4K mode, with the cheapest smaller start (1/4 in rgba8
        // if none ran)
        if four_k {
            let (pick, why) = match cheapest {
                Some((ms, f, start)) => (
                    (f, start),
                    format!("the cheapest smaller start, {ms:.2} ms"),
                ),
                None => (
                    (TexFormat::Rgba8, Start::Quarter),
                    "the smaller starts didn't run".to_string(),
                ),
            };
            if pick.0 == TexFormat::Rgba16f && g16.is_none() {
                g16 = glass(self.gl, TexFormat::Rgba16f);
            }
            let g_pick = match pick.0 {
                TexFormat::Rgba16f => g16.as_ref(),
                TexFormat::Rgba8 => g8.as_ref(),
            };
            self.four_k(g8.as_ref(), g_pick, pick, &why);
        }
    }

    /// (3): each 4K rate the connector offers, set, run in, and the mode before set again.
    fn four_k(
        &mut self,
        g8: Option<&Glass>,
        g_pick: Option<&Glass>,
        pick: (TexFormat, Start),
        why: &str,
    ) {
        let clock = self.rig.clock;
        let Some(out) = self.rig.kms.as_deref().and_then(|k| k.output.as_ref()) else {
            return emit(&skipped("4k", "no display"));
        };
        if !matches!(*self.pace, Pace::Flips) {
            return emit(&skipped(
                "4k",
                "frames are not shown here (the commit test refused, or the display was lost)",
            ));
        }
        let (before, modes, plane) = (out.mode, out.modes.clone(), out.plane_id);
        let found: Vec<(&str, Option<ModeInfo>)> = RATES
            .iter()
            .map(|&(hz, label)| (label, kms::find_mode(&modes, UHD, hz, RATE_WITHIN_HZ)))
            .collect();
        if found.iter().all(|f| f.1.is_none()) {
            return emit(&skipped(
                "4k",
                &format!(
                    "the connector offers no 3840x2160 mode at 60 Hz or 23.976/24 Hz (TV off \
                     or in standby?); it offers {}",
                    kms::modes_text(&modes)
                ),
            ));
        }
        // the switch shows the last buffer, so the first frame after it (into the first)
        // doesn't draw into the one being scanned out
        let Some(fb) = self.slots.last().and_then(|s| s.fb) else {
            return emit(&skipped("4k", "no buffer to show"));
        };
        emit(&line(&format!(
            "4k: the glass runs there: {} from a {}-size copy ({why}), and rgba8 with the full \
             chain",
            pick.0.name(),
            if pick.1 == Start::Half { "1/2" } else { "1/4" },
        )));
        let size = (scene::WIDTH, scene::HEIGHT);
        for (label, mode) in found {
            let Some(mode) = mode else {
                emit(&skipped(
                    &format!("4k {label}"),
                    "the connector doesn't offer it",
                ));
                continue;
            };
            let mt = kms::mode_text(&mode);
            if !within_budget(&format!("4k {mt}"), clock, self.budget) {
                continue;
            }
            let dst = kms::fit(size, (u32::from(mode.hdisplay), u32::from(mode.vdisplay)));
            let what = format!(
                "4k {mt}: commit test (the mode set, {}x{} AR24 linear on plane {plane} -> {}x{} \
                 at {},{}, scaled by the plane)",
                size.0, size.1, dst.w, dst.h, dst.x, dst.y,
            );
            let Some(k) = self.rig.kms.as_deref_mut() else {
                break;
            };
            match k.switch_mode(mode, fb, size, clock) {
                Ok(ms) => emit(&line(&format!(
                    "{what}: accepted; mode set and first flip in {ms:.1} ms"
                ))),
                Err(Switch::Refused(e)) => {
                    emit(&line(&format!("{what}: refused: {e}")));
                    continue;
                }
                Err(Switch::Failed(e)) => {
                    emit(&failed(&format!("4k {mt}"), &e));
                    break;
                }
            }
            let period_ms = kms::period_ns(&mode).map_or(0.0, |p| p as f64 / 1e6);
            let at = format!(" in {mt}, scaled by the plane");
            let tag = format!(" 2160p{}", short_hz(kms::refresh_hz(&mode)));
            if within_budget(&format!("4k {mt} ui"), clock, self.budget) {
                let limits = self.limits();
                let r = &mut *self.renderer;
                run_noted(
                    self.rig,
                    self.pace,
                    &format!(
                        "ui scene 1080p (gradient, 25 rounded textured cards, 30 text quads){at}"
                    ),
                    self.slots,
                    limits,
                    Some(period_ms),
                    &mut |dst, t| r.ui(dst, t),
                );
            }
            for (f, start, g) in [
                (pick.0, pick.1, g_pick),
                (TexFormat::Rgba8, Start::Full, g8),
            ] {
                let Some(g) = g else {
                    emit(&skipped(
                        &format!("4k {mt} glass {}", f.name()),
                        "no glass targets",
                    ));
                    continue;
                };
                if !within_budget(&format!("4k {mt} glass"), clock, self.budget) {
                    continue;
                }
                let name = format!("{}{at}", moving_name(f, start));
                let gpu = self.moving(&name, g, &start.chain(), 4, None, Some(period_ms));
                self.ranking.add(
                    &format!("{} 4p moving{}{tag}", short_format(f), start.label()),
                    gpu,
                );
            }
            if !matches!(*self.pace, Pace::Flips) {
                break;
            }
        }
        // the mode before, set again (also when the budget is gone)
        let Some(k) = self.rig.kms.as_deref_mut() else {
            return;
        };
        let now = k.output.as_ref().map(|o| o.mode);
        if now.is_none_or(|m| kms::same_timing(&m, &before)) {
            return;
        }
        match k.switch_mode(before, fb, size, clock) {
            Ok(ms) => emit(&line(&format!(
                "4k: {} set again (the mode before the 4k runs) in {ms:.1} ms",
                kms::mode_text(&before)
            ))),
            Err(Switch::Refused(e) | Switch::Failed(e)) => {
                emit(&failed("4k: setting the mode before again", &e));
            }
        }
        memory("after 4k");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::{PaceKind, RunResult};

    #[test]
    fn labels_are_short() {
        assert_eq!(short_hz(60.0), "60");
        assert_eq!(short_hz(59.94006), "59.94");
        assert_eq!(short_hz(23.976), "23.976");
        assert_eq!(short_hz(24.0), "24");
        assert_eq!(short_format(TexFormat::Rgba16f), "16f");
        assert_eq!(short_format(TexFormat::Rgba8), "8");
        assert_eq!(Start::Quarter.label(), " 1/4");
    }

    #[test]
    fn the_names_say_what_was_run() {
        // the full chain's name is phase 1's moving-backdrop name, in the format asked
        assert_eq!(
            moving_name(TexFormat::Rgba8, Start::Full),
            "glass 1080p rgba8, 4 panels over a moving backdrop (a pattern standing in for \
             video, redrawn and blurred every frame)"
        );
        let q = moving_name(TexFormat::Rgba16f, Start::Quarter);
        assert!(
            q.starts_with("glass 1080p rgba16f, 4 panels over a moving backdrop, blur from a 1/4")
        );
        assert!(q.contains("at a 0.62 texel step"), "{q}");
        assert!(q.contains("spread 7.6 px, the full chain's 7.6 px"), "{q}");
        let h = moving_name(TexFormat::Rgba8, Start::Half);
        assert!(h.contains("one downsample pass to 1/2, then down to 1/8 and up to 1/2"));
        let r = region_name(TexFormat::Rgba8, 1, 64);
        assert!(
            r.starts_with("glass 1080p rgba8, 1 panel over a moving backdrop, blur only where")
        );
        assert!(
            r.contains("a 64 px margin: 1 region, 81% of the frame"),
            "{r}"
        );
        assert!(region_name(TexFormat::Rgba16f, 4, 64).contains("4 panels over"));
        // the longest line, a 4K run's with every figure and the flip interval, isn't cut
        let mut run = RunResult::new(
            &format!("{q} in 3840x2160@23.976, scaled by the plane"),
            PaceKind::Flipped,
        );
        for v in [14.49, 14.65, 140.0] {
            run.gpu.push(v);
            run.fence.push(v);
            run.cpu.push(v);
            run.slack.push(-v);
            run.flip_interval.push(v);
        }
        (run.frames, run.missed, run.gpu_missing) = (10_000, 10_000, 10_000);
        (run.first_gpu, run.first_fence, run.first_cpu) = (Some(100.0), Some(100.0), Some(100.0));
        run.busy = Some((100.0, 100.0));
        run.note_flip_interval(41.708);
        run.notes.push("GL error 0x0505".to_string());
        run.notes
            .push("gpu timer disjoint: its times are suspect".to_string());
        let l = run.line();
        assert!(!l.ends_with("[cut]") && l.len() < 900, "{} {l}", l.len());
    }

    #[test]
    fn the_chains_match_their_starts() {
        assert_eq!(Start::Full.chain(), blur::full());
        assert_eq!(Start::Half.chain().passes[0].to.level(), 1);
        assert_eq!(Start::Quarter.chain().passes[0].to.level(), 2);
    }
}
