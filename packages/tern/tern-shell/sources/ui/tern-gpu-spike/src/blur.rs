// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The blur chains as data: which passes, from which target to which, at what step; how far
//! each one spreads a point in frame pixels (a 1-D model of the shaders' taps); and the
//! regions a blur restricted to the panels covers. The renderer runs a chain as it is here;
//! nothing in this file touches GL.
//!
//! Phase 1's chain starts at the 1080p backdrop: down to 1/2, 1/4 and 1/8 (the dual filter's
//! down pass, `shaders::DOWN_FS`) and back up to 1/4 and 1/2 (`UP_FS`); the glass reads the
//! 1/2. Phase 2a's chains start from a smaller copy of the backdrop, made by one downsample
//! pass, and are tuned to spread a point as far as phase 1's chain does, so they look the
//! same: the blur's strength lives in its coarse levels, which every chain keeps.

use crate::scene::{self, Quad};

/// A target of the blur: the backdrop at 1080p, or a level of the pyramid (the frame's size
/// divided by 2^n), going down or going up (a pass never reads the target it writes, so the
/// levels going up have targets of their own).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Buf {
    Backdrop,
    Down(u32),
    Up(u32),
}

impl Buf {
    /// The frame's size is divided by 2^level.
    pub fn level(self) -> u32 {
        match self {
            Buf::Backdrop => 0,
            Buf::Down(n) | Buf::Up(n) => n,
        }
    }
}

/// What a pass draws with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    /// One bilinear tap (`COPY_FS`): at half the size, the average of 2x2 texels.
    Copy,
    /// The dual filter's down pass (`DOWN_FS`): the centre and four diagonal taps `step`
    /// source texels away.
    Down,
    /// The dual filter's up pass (`UP_FS`): eight taps, `step` source texels being half the
    /// reach of the axis taps.
    Up,
}

/// One pass: `from` sampled into all of `to` (or the regions of it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pass {
    pub filter: Filter,
    pub from: Buf,
    pub to: Buf,
    /// In source texels: the value `Renderer::pass` turns into the shader's `u_step`.
    pub step: f32,
}

/// The passes in order, and the target the glass reads.
#[derive(Clone, Debug, PartialEq)]
pub struct Chain {
    pub passes: Vec<Pass>,
    pub out: Buf,
}

const fn pass(filter: Filter, from: Buf, to: Buf, step: f32) -> Pass {
    Pass {
        filter,
        from,
        to,
        step,
    }
}

/// Phase 1's up step: half a source texel.
const UP_STEP: f32 = 0.5;
/// The up step of the chain from a 1/4-size copy, which has one level fewer above its
/// coarsest: wider, so the chain spreads a point as far as phase 1's (the tests hold it).
pub const QUARTER_UP_STEP: f32 = 0.62;

/// Phase 1's chain: from the backdrop down to 1/8 and up to 1/2.
pub fn full() -> Chain {
    use Buf::{Backdrop, Down, Up};
    Chain {
        passes: vec![
            pass(Filter::Down, Backdrop, Down(1), 1.0),
            pass(Filter::Down, Down(1), Down(2), 1.0),
            pass(Filter::Down, Down(2), Down(3), 1.0),
            pass(Filter::Up, Down(3), Up(2), UP_STEP),
            pass(Filter::Up, Up(2), Up(1), UP_STEP),
        ],
        out: Up(1),
    }
}

/// From a 1/2-size copy (one bilinear tap per texel), then as phase 1 from 1/2 on.
pub fn from_half() -> Chain {
    use Buf::{Backdrop, Down, Up};
    Chain {
        passes: vec![
            pass(Filter::Copy, Backdrop, Down(1), 1.0),
            pass(Filter::Down, Down(1), Down(2), 1.0),
            pass(Filter::Down, Down(2), Down(3), 1.0),
            pass(Filter::Up, Down(3), Up(2), UP_STEP),
            pass(Filter::Up, Up(2), Up(1), UP_STEP),
        ],
        out: Up(1),
    }
}

/// From a 1/4-size copy (the down filter straight from 1080p to 1/4, its taps covering the
/// 4x4 texels under each), down to 1/8 and up to 1/4, which the glass reads.
pub fn from_quarter() -> Chain {
    use Buf::{Backdrop, Down, Up};
    Chain {
        passes: vec![
            pass(Filter::Down, Backdrop, Down(2), 1.0),
            pass(Filter::Down, Down(2), Down(3), 1.0),
            pass(Filter::Up, Down(3), Up(2), QUARTER_UP_STEP),
        ],
        out: Up(2),
    }
}

/// A pass's taps along one axis: (offset in source texels, weight). The 2-D taps projected
/// onto x; every kernel here is the same along y.
fn taps(filter: Filter, step: f64) -> Vec<(f64, f64)> {
    match filter {
        Filter::Copy => vec![(0.0, 1.0)],
        // centre 4/8; the four diagonal taps 1/8 each, two on either side
        Filter::Down => vec![(0.0, 0.5), (-step, 0.25), (step, 0.25)],
        // the axis taps at 2 steps 1/12 each (the two on y project to 0), the diagonals at
        // one step 2/12 each (two on either side)
        Filter::Up => vec![
            (-2.0 * step, 1.0 / 12.0),
            (2.0 * step, 1.0 / 12.0),
            (0.0, 2.0 / 12.0),
            (-step, 4.0 / 12.0),
            (step, 4.0 / 12.0),
        ],
    }
}

/// Linear filtering of a row at `pos` (texel units, texel i's centre at i + 0.5), clamped
/// at the edges as the textures are.
fn sample(row: &[f64], pos: f64) -> f64 {
    let Some(last) = row.len().checked_sub(1) else {
        return 0.0;
    };
    let p = pos - 0.5;
    let i = p.floor();
    let f = p - i;
    let at = |k: f64| row[(k.max(0.0) as usize).min(last)];
    at(i) * (1.0 - f) + at(i + 1.0) * f
}

/// A row of `n_out` texels, each the pass's taps around its centre in `src`.
fn run_pass(src: &[f64], n_out: usize, filter: Filter, step: f64) -> Vec<f64> {
    let scale = src.len() as f64 / n_out.max(1) as f64;
    let taps = taps(filter, step);
    (0..n_out)
        .map(|j| {
            let c = (j as f64 + 0.5) * scale;
            taps.iter().map(|&(o, w)| w * sample(src, c + o)).sum()
        })
        .collect()
}

/// What the glass sees of a point of the backdrop at pixel `at` of a row `n` pixels long:
/// the chain run on the row, then the blurred target read at each pixel's centre.
fn response(chain: &Chain, n: usize, at: usize) -> Vec<f64> {
    let mut rows: Vec<(Buf, Vec<f64>)> = Vec::new();
    let mut impulse = vec![0.0; n];
    if let Some(v) = impulse.get_mut(at) {
        *v = 1.0;
    }
    rows.push((Buf::Backdrop, impulse));
    for p in &chain.passes {
        let Some(src) = rows.iter().find(|(b, _)| *b == p.from).map(|(_, r)| r) else {
            return vec![0.0; n];
        };
        let out = run_pass(
            src,
            n.div_ceil(1 << p.to.level()),
            p.filter,
            f64::from(p.step),
        );
        rows.retain(|(b, _)| *b != p.to);
        rows.push((p.to, out));
    }
    let Some(blurred) = rows.iter().find(|(b, _)| *b == chain.out).map(|(_, r)| r) else {
        return vec![0.0; n];
    };
    let scale = blurred.len() as f64 / n as f64;
    (0..n)
        .map(|x| sample(blurred, (x as f64 + 0.5) * scale))
        .collect()
}

/// How far a chain spreads a point, in 1080p pixels along one axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spread {
    /// The standard deviation of a point's response (as a Gaussian blur's sigma).
    pub sigma_px: f64,
    /// The farthest pixel the point reaches: how far garbage outside a blurred region
    /// creeps into it.
    pub reach_px: u32,
}

/// A chain's spread, from the 1-D model, averaged over the point's position against the
/// coarsest level's grid.
pub fn spread(chain: &Chain) -> Spread {
    const N: usize = 512;
    const PHASES: usize = 8;
    let mut var = 0.0;
    let mut reach = 0;
    for phase in 0..PHASES {
        let at = N / 2 + phase;
        let r = response(chain, N, at);
        let total: f64 = r.iter().sum();
        if total <= 0.0 {
            continue;
        }
        let centre = |x: usize| x as f64 - at as f64;
        let mean = r
            .iter()
            .enumerate()
            .map(|(x, v)| centre(x) * v)
            .sum::<f64>()
            / total;
        var += r
            .iter()
            .enumerate()
            .map(|(x, v)| (centre(x) - mean).powi(2) * v)
            .sum::<f64>()
            / total;
        for (x, v) in r.iter().enumerate() {
            if v.abs() > 1e-9 {
                reach = reach.max(x.abs_diff(at));
            }
        }
    }
    Spread {
        sigma_px: (var / PHASES as f64).sqrt(),
        reach_px: u32::try_from(reach).unwrap_or(u32::MAX),
    }
}

/// The glass's refraction bends its read of the blur this far at most, in pixels (`GLASS_FS`:
/// `rim * rim * 22.0`).
pub const BEND_PX: u32 = 22;
/// Regions are whole texels of the coarsest level (1/8).
pub const ALIGN: u32 = 8;

/// The margin a region needs around a panel: the chain's reach (garbage outside the region
/// creeps in that far), the refraction's bend, and the glass's bilinear read of the blurred
/// target (a texel of it), rounded up to whole texels of 1/8.
pub fn margin(chain: &Chain) -> u32 {
    let read = 1u32 << chain.out.level();
    (spread(chain).reach_px + BEND_PX + read).next_multiple_of(ALIGN)
}

/// A part of the 1080p frame, in pixels, top-down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Region {
    fn end(self) -> (u32, u32) {
        (self.x + self.w, self.y + self.h)
    }

    /// Whether the two overlap or touch.
    fn meets(self, o: Region) -> bool {
        let (ax, ay) = self.end();
        let (bx, by) = o.end();
        self.x <= bx && o.x <= ax && self.y <= by && o.y <= ay
    }

    fn union(self, o: Region) -> Region {
        let (ax, ay) = self.end();
        let (bx, by) = o.end();
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Region {
            x,
            y,
            w: ax.max(bx) - x,
            h: ay.max(by) - y,
        }
    }

    /// The same part of a level 1/2^level of the frame, whole texels outward, within
    /// `size` (the level's target).
    pub fn at_level(self, level: u32, size: (u32, u32)) -> Region {
        let d = 1u32 << level.min(16);
        let (x0, y0) = ((self.x / d).min(size.0), (self.y / d).min(size.1));
        let (ex, ey) = self.end();
        let (x1, y1) = (ex.div_ceil(d).min(size.0), ey.div_ceil(d).min(size.1));
        Region {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    }
}

/// The regions a blur restricted to `panels` covers: each panel grown by `margin`, out to
/// whole texels of 1/8, within the frame; regions that meet merged into one (so no pixel is
/// blurred twice).
pub fn regions(panels: &[Quad], margin: u32) -> Vec<Region> {
    let (fw, fh) = (scene::WIDTH, scene::HEIGHT);
    let edge = |v: f32, grow: i64, up: bool, max: u32| -> u32 {
        let v = if up { v.ceil() } else { v.floor() } as i64 + grow;
        let a = i64::from(ALIGN);
        let v = if up {
            (v + a - 1).div_euclid(a) * a
        } else {
            v.div_euclid(a) * a
        };
        v.clamp(0, i64::from(max)) as u32
    };
    let m = i64::from(margin);
    let mut out: Vec<Region> = panels
        .iter()
        .filter_map(|q| {
            let (x0, y0) = (edge(q.x, -m, false, fw), edge(q.y, -m, false, fh));
            let (x1, y1) = (edge(q.x + q.w, m, true, fw), edge(q.y + q.h, m, true, fh));
            (x1 > x0 && y1 > y0).then_some(Region {
                x: x0,
                y: y0,
                w: x1 - x0,
                h: y1 - y0,
            })
        })
        .collect();
    'merge: loop {
        for i in 0..out.len() {
            for j in i + 1..out.len() {
                if out[i].meets(out[j]) {
                    out[i] = out[i].union(out[j]);
                    out.swap_remove(j);
                    continue 'merge;
                }
            }
        }
        break;
    }
    out.sort_by_key(|r| (r.y, r.x));
    out
}

/// The share of the frame the regions cover, 0 to 1.
pub fn coverage(regions: &[Region]) -> f64 {
    let area: u64 = regions
        .iter()
        .map(|r| u64::from(r.w) * u64::from(r.h))
        .sum();
    area as f64 / (f64::from(scene::WIDTH) * f64::from(scene::HEIGHT))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_1_s_chain_is_its_old_loop() {
        // down three levels at one source texel, up two at half a texel, the 1/2 read
        let c = full();
        let downs: Vec<_> = c.passes.iter().take(3).collect();
        assert!(
            downs
                .iter()
                .all(|p| p.filter == Filter::Down && p.step == 1.0)
        );
        assert_eq!(
            downs.iter().map(|p| (p.from, p.to)).collect::<Vec<_>>(),
            vec![
                (Buf::Backdrop, Buf::Down(1)),
                (Buf::Down(1), Buf::Down(2)),
                (Buf::Down(2), Buf::Down(3)),
            ]
        );
        let ups: Vec<_> = c.passes.iter().skip(3).collect();
        assert_eq!(
            ups.iter().map(|p| (p.from, p.to)).collect::<Vec<_>>(),
            vec![(Buf::Down(3), Buf::Up(2)), (Buf::Up(2), Buf::Up(1))]
        );
        assert!(ups.iter().all(|p| p.filter == Filter::Up && p.step == 0.5));
        assert_eq!(c.out, Buf::Up(1));
    }

    #[test]
    fn every_chain_reads_what_was_written_before() {
        for c in [full(), from_half(), from_quarter()] {
            let mut written = vec![Buf::Backdrop];
            for p in &c.passes {
                assert!(written.contains(&p.from), "{p:?}");
                assert_ne!(p.from, p.to);
                // down passes go down, up passes one level up, the copy one level down
                match p.filter {
                    Filter::Down => assert!(p.to.level() > p.from.level()),
                    Filter::Up => assert_eq!(p.to.level() + 1, p.from.level()),
                    Filter::Copy => assert_eq!(p.to.level(), p.from.level() + 1),
                }
                assert!(p.to.level() <= 3, "phase 1's targets go down to 1/8");
                written.push(p.to);
            }
            assert!(written.contains(&c.out));
            // every chain keeps phase 1's coarsest level, where the strength is
            assert!(c.passes.iter().any(|p| p.to == Buf::Down(3)));
        }
        // the smaller starts never read the backdrop at full size past their first pass
        for c in [from_half(), from_quarter()] {
            assert_eq!(c.passes[0].from, Buf::Backdrop);
            assert!(c.passes[1..].iter().all(|p| p.from != Buf::Backdrop));
        }
        assert_eq!(from_half().passes[0].to.level(), 1);
        assert_eq!(from_quarter().passes[0].to.level(), 2);
        assert_eq!(from_quarter().out.level(), 2);
    }

    #[test]
    fn the_model_filters_as_the_shaders_do() {
        // each pass's taps sum to 1 (nothing brightens or darkens)
        for f in [Filter::Copy, Filter::Down, Filter::Up] {
            let sum: f64 = taps(f, 0.7).iter().map(|t| t.1).sum();
            assert!((sum - 1.0).abs() < 1e-12, "{f:?}");
        }
        // linear filtering: at a centre the texel, halfway the mean, clamped at the edges
        let row = [0.0, 1.0, 3.0];
        assert_eq!(sample(&row, 1.5), 1.0);
        assert_eq!(sample(&row, 2.0), 2.0);
        assert_eq!(sample(&row, -4.0), 0.0);
        assert_eq!(sample(&row, 9.0), 3.0);
        assert_eq!(sample(&[], 1.0), 0.0);
        // a copy to half the size averages pairs
        assert_eq!(
            run_pass(&[2.0, 4.0, 6.0, 8.0], 2, Filter::Copy, 1.0),
            vec![3.0, 7.0]
        );
        // a point keeps its weight through a chain, on average over its place against the
        // coarse grids (the down filter at 4:1 weighs the inner texels of each 4x4 more)
        for c in [full(), from_half(), from_quarter()] {
            let total: f64 = (256..264)
                .map(|at| response(&c, 512, at).iter().sum::<f64>())
                .sum::<f64>()
                / 8.0;
            assert!((total - 1.0).abs() < 1e-6, "{total}");
        }
    }

    #[test]
    fn the_smaller_starts_blur_as_strongly_as_phase_1() {
        let base = spread(&full());
        // the dual filter down to 1/8 and back to 1/2: a sigma of about 7 or 8 pixels
        assert!((6.0..9.0).contains(&base.sigma_px), "{base:?}");
        for (name, c) in [("1/2", from_half()), ("1/4", from_quarter())] {
            let s = spread(&c);
            let ratio = s.sigma_px / base.sigma_px;
            assert!((ratio - 1.0).abs() < 0.03, "{name}: {s:?} against {base:?}");
        }
        // without the wider up step, the 1/4 start would blur visibly less
        let mut narrow = from_quarter();
        narrow.passes[2].step = 0.5;
        assert!(spread(&narrow).sigma_px / base.sigma_px < 0.95);
    }

    #[test]
    fn the_margin_covers_the_reach_and_the_bend() {
        for c in [full(), from_half(), from_quarter()] {
            let s = spread(&c);
            let m = margin(&c);
            assert!(s.reach_px > 0 && s.reach_px < 100, "{s:?}");
            assert!(m >= s.reach_px + BEND_PX, "{m} {s:?}");
            assert_eq!(m % ALIGN, 0);
        }
    }

    fn quad(x: f32, y: f32, w: f32, h: f32) -> Quad {
        Quad {
            x,
            y,
            w,
            h,
            radius: 0.0,
            uv: [0.0; 4],
            solid: 1.0,
            color: [0.0; 4],
        }
    }

    #[test]
    fn regions_grow_align_clamp_and_merge() {
        let r = |x, y, w, h| Region { x, y, w, h };
        // grown by 16 and out to multiples of 8
        assert_eq!(
            regions(&[quad(101.5, 203.0, 50.0, 20.0)], 16),
            vec![r(80, 184, 88, 56)]
        );
        // clamped to the frame
        assert_eq!(
            regions(&[quad(-30.0, 1000.0, 100.0, 200.0)], 8),
            vec![r(0, 992, 80, 88)]
        );
        // two far apart stay two (sorted top-down); two whose margins meet become one
        assert_eq!(
            regions(
                &[
                    quad(1000.0, 500.0, 100.0, 100.0),
                    quad(0.0, 0.0, 100.0, 100.0)
                ],
                8
            ),
            vec![r(0, 0, 112, 112), r(992, 488, 120, 120)]
        );
        assert_eq!(
            regions(
                &[quad(0.0, 0.0, 100.0, 100.0), quad(120.0, 0.0, 100.0, 100.0)],
                16
            ),
            vec![r(0, 0, 240, 120)]
        );
        // off the frame: nothing
        assert!(regions(&[quad(3000.0, 0.0, 10.0, 10.0)], 8).is_empty());
        assert!(regions(&[], 8).is_empty());
        assert_eq!(coverage(&[r(0, 0, 960, 1080)]), 0.5);
    }

    #[test]
    fn phase_1_s_panels_leave_little_unblurred() {
        // the panels share 1600x840 whatever their number, so their regions (merged) cover
        // most of the frame: the restricted blur saves at most the rest
        let m = margin(&full());
        for n in [1, 4] {
            for t in [0.0, 2.5] {
                let rs = regions(&scene::panels(n, t), m);
                assert_eq!(rs.len(), 1, "{n} at {t}: {rs:?}");
                let c = coverage(&rs);
                assert!((0.7..0.95).contains(&c), "{n} at {t}: {c}");
                // every panel with its margin is inside (as far as the frame goes)
                let r = rs[0];
                let (fw, fh) = (scene::WIDTH as f32, scene::HEIGHT as f32);
                for p in scene::panels(n, t) {
                    let m = m as f32;
                    assert!((p.x - m).max(0.0) >= r.x as f32);
                    assert!((p.y - m).max(0.0) >= r.y as f32);
                    assert!((p.x + p.w + m).min(fw) <= (r.x + r.w) as f32);
                    assert!((p.y + p.h + m).min(fh) <= (r.y + r.h) as f32);
                }
            }
        }
    }

    #[test]
    fn a_region_at_a_level_is_whole_texels_within_the_target() {
        let r = Region {
            x: 72,
            y: 40,
            w: 1776,
            h: 1000,
        };
        assert_eq!(r.at_level(0, (1920, 1080)), r);
        assert_eq!(
            r.at_level(3, (240, 135)),
            Region {
                x: 9,
                y: 5,
                w: 222,
                h: 125
            }
        );
        // past the target: cut to it
        let wide = Region {
            x: 1900,
            y: 0,
            w: 100,
            h: 8,
        };
        assert_eq!(
            wide.at_level(1, (960, 540)),
            Region {
                x: 950,
                y: 0,
                w: 10,
                h: 4
            }
        );
    }
}
