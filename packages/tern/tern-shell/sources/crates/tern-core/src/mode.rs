// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Choosing a display mode for a frame rate, and where the picture goes on it.
//!
//! A mode's refresh rate is measured from its pixel clock and totals, never from the integer
//! `vrefresh` the kernel also reports: 3840x2160 comes once at 297000 kHz (24.000 Hz) and once
//! at 296703 kHz (23.976 Hz), and both say `vrefresh` 24.

use std::fmt;

/// `DRM_MODE_FLAG_INTERLACE`.
pub const FLAG_INTERLACE: u32 = 1 << 4;
/// `DRM_MODE_FLAG_DBLSCAN`.
pub const FLAG_DBLSCAN: u32 = 1 << 5;
/// `DRM_MODE_TYPE_PREFERRED`.
pub const TYPE_PREFERRED: u32 = 1 << 3;

/// A display mode as the connector lists it: the fields of `struct drm_mode_modeinfo`, so the
/// display module can turn it back into a `MODE_ID` blob unchanged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModeTiming {
    pub clock_khz: u32,
    pub hdisplay: u16,
    pub hsync_start: u16,
    pub hsync_end: u16,
    pub htotal: u16,
    pub hskew: u16,
    pub vdisplay: u16,
    pub vsync_start: u16,
    pub vsync_end: u16,
    pub vtotal: u16,
    pub vscan: u16,
    pub vrefresh: u32,
    pub flags: u32,
    pub type_: u32,
    pub name: String,
}

impl ModeTiming {
    /// The refresh rate as an exact fraction of Hz: pixel clock over the frame's pixel count,
    /// doubled for interlaced modes, halved for doublescan, divided by vscan.
    pub fn refresh(&self) -> Option<(u64, u64)> {
        let mut num = u64::from(self.clock_khz) * 1000;
        let mut den = u64::from(self.htotal) * u64::from(self.vtotal);
        if self.flags & FLAG_INTERLACE != 0 {
            num *= 2;
        }
        if self.flags & FLAG_DBLSCAN != 0 {
            den *= 2;
        }
        if self.vscan > 1 {
            den *= u64::from(self.vscan);
        }
        if num == 0 || den == 0 {
            return None;
        }
        Some((num, den))
    }

    /// The refresh rate in millihertz, rounded (23976 for 23.976 Hz); 0 when unknown.
    pub fn refresh_millihertz(&self) -> u32 {
        match self.refresh() {
            Some((num, den)) => ((num * 1000 + den / 2) / den) as u32,
            None => 0,
        }
    }

    /// One refresh period in microseconds; 0 when unknown.
    pub fn period_us(&self) -> i64 {
        match self.refresh() {
            Some((num, den)) => ((den as u128 * 1_000_000 + num as u128 / 2) / num as u128) as i64,
            None => 0,
        }
    }

    pub fn interlaced(&self) -> bool {
        self.flags & FLAG_INTERLACE != 0
    }

    pub fn preferred(&self) -> bool {
        self.type_ & TYPE_PREFERRED != 0
    }

    pub fn same_size(&self, other: &ModeTiming) -> bool {
        self.hdisplay == other.hdisplay && self.vdisplay == other.vdisplay
    }
}

impl fmt::Display for ModeTiming {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mhz = self.refresh_millihertz();
        write!(
            f,
            "{}x{}{}@{}.{:03}",
            self.hdisplay,
            self.vdisplay,
            if self.interlaced() { "i" } else { "" },
            mhz / 1000,
            mhz % 1000
        )?;
        write!(
            f,
            " (clock {} kHz, total {}x{})",
            self.clock_khz, self.htotal, self.vtotal
        )
    }
}

/// A frame rate as the stream declares it, for example 24000/1001.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameRate {
    pub num: u32,
    pub den: u32,
}

impl FrameRate {
    pub const fn new(num: u32, den: u32) -> Self {
        Self { num, den }
    }

    pub fn is_known(&self) -> bool {
        self.num > 0 && self.den > 0
    }

    pub fn fps(&self) -> f64 {
        if self.is_known() {
            f64::from(self.num) / f64::from(self.den)
        } else {
            0.0
        }
    }

    /// One frame in microseconds, rounded; 0 when unknown.
    pub fn frame_us(&self) -> i64 {
        if !self.is_known() {
            return 0;
        }
        let num = i64::from(self.num);
        (i64::from(self.den) * 1_000_000 + num / 2) / num
    }
}

impl fmt::Display for FrameRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_known() {
            write!(f, "{:.3} ({}/{})", self.fps(), self.num, self.den)
        } else {
            f.write_str("unknown")
        }
    }
}

/// How the chosen mode relates to the content's frame rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeMatch {
    /// Same size as the UI mode, refresh equal to the frame rate.
    Exact,
    /// Same size, refresh an integer multiple of the frame rate: each frame shown n times.
    Multiple(u32),
    /// Another size with refresh equal to the frame rate (the plane scales).
    OtherSize,
    /// Another size with refresh a multiple of the frame rate.
    OtherSizeMultiple(u32),
    /// Nothing fits: the UI mode stays, and frames are dropped or repeated to follow the clock.
    None,
}

impl ModeMatch {
    /// Refreshes per frame when the cadence is locked, `None` when it is not.
    pub fn cadence(&self) -> Option<u32> {
        match self {
            ModeMatch::Exact | ModeMatch::OtherSize => Some(1),
            ModeMatch::Multiple(n) | ModeMatch::OtherSizeMultiple(n) => Some(*n),
            ModeMatch::None => None,
        }
    }
}

impl fmt::Display for ModeMatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ModeMatch::Exact => f.write_str("exact"),
            ModeMatch::Multiple(n) => write!(f, "{n}x"),
            ModeMatch::OtherSize => f.write_str("exact, other size"),
            ModeMatch::OtherSizeMultiple(n) => write!(f, "{n}x, other size"),
            ModeMatch::None => f.write_str("no match"),
        }
    }
}

/// What the choice may do; the defaults are the brief's
/// (docs/logs/2026-12-12-m0-playback-recipe.md, 3.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModePolicy {
    /// Relative tolerance between a mode's refresh and n times the frame rate, in parts per
    /// million. 23.976 and 24 differ by 1000 ppm, so anything well under that tells them apart.
    pub tolerance_ppm: u32,
    /// The highest multiple of the frame rate accepted (1: exact only).
    pub max_multiple: u32,
    /// Whether a mode of another size may be chosen for an exact rate.
    pub allow_other_size: bool,
}

impl Default for ModePolicy {
    fn default() -> Self {
        Self {
            tolerance_ppm: 500,
            max_multiple: 4,
            allow_other_size: true,
        }
    }
}

/// The chosen mode: an index into the list given to [`choose_mode`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeChoice {
    pub index: usize,
    pub kind: ModeMatch,
}

/// Whether `mode` refreshes at `multiple` times `rate`, within `tolerance_ppm`.
pub fn refresh_matches(
    mode: &ModeTiming,
    rate: FrameRate,
    multiple: u32,
    tolerance_ppm: u32,
) -> bool {
    let Some((rnum, rden)) = mode.refresh() else {
        return false;
    };
    if !rate.is_known() || multiple == 0 {
        return false;
    }
    // refresh = rnum/rden, target = multiple*num/den; compare rnum*den with target*rden
    let lhs = u128::from(rnum) * u128::from(rate.den);
    let rhs = u128::from(multiple) * u128::from(rate.num) * u128::from(rden);
    let diff = lhs.abs_diff(rhs);
    diff * 1_000_000 <= rhs * u128::from(tolerance_ppm)
}

/// Chooses the mode for content at `rate`, given the connector's modes and the index of the UI
/// mode (the one in use before playback). In order:
/// 1. the UI mode's size, refresh equal to the frame rate;
/// 2. the UI mode's size, refresh 2, 3 ... `max_multiple` times the frame rate;
/// 3. another size with an exact rate (the largest), then with a multiple;
/// 4. the UI mode itself, as "no match".
///
/// Interlaced modes are never chosen. Among equal candidates the UI mode itself, then the
/// connector's preferred mode, then the first listed wins.
pub fn choose_mode(
    modes: &[ModeTiming],
    ui: usize,
    rate: FrameRate,
    policy: &ModePolicy,
) -> ModeChoice {
    let none = ModeChoice {
        index: ui,
        kind: ModeMatch::None,
    };
    let Some(ui_mode) = modes.get(ui) else {
        return none;
    };
    if !rate.is_known() {
        return none;
    }
    let max_multiple = policy.max_multiple.max(1);
    let usable = |m: &&ModeTiming| !m.interlaced() && m.refresh().is_some();

    let pick = |same_size: bool, multiple: u32| -> Option<usize> {
        let mut best: Option<(usize, (bool, bool, u64))> = None;
        for (i, m) in modes.iter().enumerate() {
            if !usable(&m) || m.same_size(ui_mode) != same_size {
                continue;
            }
            if !refresh_matches(m, rate, multiple, policy.tolerance_ppm) {
                continue;
            }
            let area = u64::from(m.hdisplay) * u64::from(m.vdisplay);
            let rank = (i == ui, m.preferred(), area);
            let better = match best {
                None => true,
                Some((_, b)) => {
                    // larger area first for other sizes; then the UI mode; then preferred
                    if same_size {
                        (rank.0, rank.1) > (b.0, b.1)
                    } else {
                        (rank.2, rank.0, rank.1) > (b.2, b.0, b.1)
                    }
                }
            };
            if better {
                best = Some((i, rank));
            }
        }
        best.map(|(i, _)| i)
    };

    if let Some(i) = pick(true, 1) {
        return ModeChoice {
            index: i,
            kind: ModeMatch::Exact,
        };
    }
    for n in 2..=max_multiple {
        if let Some(i) = pick(true, n) {
            return ModeChoice {
                index: i,
                kind: ModeMatch::Multiple(n),
            };
        }
    }
    if policy.allow_other_size {
        if let Some(i) = pick(false, 1) {
            return ModeChoice {
                index: i,
                kind: ModeMatch::OtherSize,
            };
        }
        for n in 2..=max_multiple {
            if let Some(i) = pick(false, n) {
                return ModeChoice {
                    index: i,
                    kind: ModeMatch::OtherSizeMultiple(n),
                };
            }
        }
    }
    none
}

/// A rectangle on the screen or in a buffer, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// Where a picture of `src_w` x `src_h` pixels with sample aspect `sar` (num, den; 0 or 0/0
/// means square) goes on a `dst_w` x `dst_h` screen: as large as fits, aspect kept, centred,
/// position and size rounded to even numbers (chroma-friendly, as players do).
pub fn fit_rect(src_w: u32, src_h: u32, sar: (u32, u32), dst_w: u32, dst_h: u32) -> Rect {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return Rect {
            x: 0,
            y: 0,
            w: dst_w,
            h: dst_h,
        };
    }
    let (sar_num, sar_den) = if sar.0 == 0 || sar.1 == 0 {
        (1, 1)
    } else {
        sar
    };
    // display aspect = src_w*sar_num / (src_h*sar_den), compared with dst_w/dst_h
    let pic_w = u128::from(src_w) * u128::from(sar_num);
    let pic_h = u128::from(src_h) * u128::from(sar_den);
    let even = |v: u128| -> u32 { (v.div_ceil(2) * 2).min(u128::from(u32::MAX)) as u32 };
    let (w, h) = if pic_w * u128::from(dst_h) >= pic_h * u128::from(dst_w) {
        // wider than the screen: full width, bars top and bottom
        let h = (u128::from(dst_w) * pic_h + pic_w / 2) / pic_w;
        (dst_w, even(h).min(dst_h))
    } else {
        let w = (u128::from(dst_h) * pic_w + pic_h / 2) / pic_h;
        (even(w).min(dst_w), dst_h)
    };
    let x = (dst_w - w) / 2 / 2 * 2;
    let y = (dst_h - h) / 2 / 2 * 2;
    Rect { x, y, w, h }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A CEA-861 timing: size, clock and totals (the sync positions don't matter here).
    pub fn cea(
        w: u16,
        h: u16,
        clock_khz: u32,
        htotal: u16,
        vtotal: u16,
        preferred: bool,
    ) -> ModeTiming {
        let mhz = ModeTiming {
            clock_khz,
            htotal,
            vtotal,
            ..Default::default()
        }
        .refresh_millihertz();
        ModeTiming {
            clock_khz,
            hdisplay: w,
            hsync_start: w + 8,
            hsync_end: w + 16,
            htotal,
            vdisplay: h,
            vsync_start: h + 4,
            vsync_end: h + 9,
            vtotal,
            vrefresh: (mhz + 500) / 1000,
            type_: if preferred {
                TYPE_PREFERRED | 0x40
            } else {
                0x40
            },
            name: format!("{w}x{h}"),
            ..Default::default()
        }
    }

    /// The mode list of a typical 4K HDR TV: CEA modes plus the kernel's 1000/1001 twins.
    pub fn tv_modes() -> Vec<ModeTiming> {
        vec![
            cea(3840, 2160, 594000, 4400, 2250, true),  // 0: 60
            cea(3840, 2160, 593407, 4400, 2250, false), // 1: 59.94
            cea(3840, 2160, 594000, 5280, 2250, false), // 2: 50
            cea(3840, 2160, 297000, 4400, 2250, false), // 3: 30
            cea(3840, 2160, 296703, 4400, 2250, false), // 4: 29.97
            cea(3840, 2160, 297000, 5280, 2250, false), // 5: 25
            cea(3840, 2160, 297000, 5500, 2250, false), // 6: 24
            cea(3840, 2160, 296703, 5500, 2250, false), // 7: 23.976
            cea(1920, 1080, 148500, 2200, 1125, false), // 8: 60
            cea(1920, 1080, 148352, 2200, 1125, false), // 9: 59.94
            cea(1920, 1080, 148500, 2640, 1125, false), // 10: 50
            cea(1920, 1080, 74250, 2750, 1125, false),  // 11: 24
            cea(1920, 1080, 74176, 2750, 1125, false),  // 12: 23.976
            ModeTiming {
                flags: FLAG_INTERLACE,
                ..cea(1920, 1080, 74250, 2200, 1125, false)
            }, // 13: 1080i60
            cea(1280, 720, 74250, 1650, 750, false),    // 14: 720p60
        ]
    }

    const R23976: FrameRate = FrameRate::new(24000, 1001);
    const R24: FrameRate = FrameRate::new(24, 1);
    const R25: FrameRate = FrameRate::new(25, 1);
    const R2997: FrameRate = FrameRate::new(30000, 1001);
    const R50: FrameRate = FrameRate::new(50, 1);
    const R5994: FrameRate = FrameRate::new(60000, 1001);
    const R60: FrameRate = FrameRate::new(60, 1);

    fn choose(modes: &[ModeTiming], rate: FrameRate) -> ModeChoice {
        choose_mode(modes, 0, rate, &ModePolicy::default())
    }

    #[test]
    fn refresh_is_measured_from_the_clock() {
        let m = tv_modes();
        assert_eq!(m[6].refresh_millihertz(), 24000);
        assert_eq!(m[7].refresh_millihertz(), 23976);
        assert_eq!(m[0].refresh_millihertz(), 60000);
        assert_eq!(m[1].refresh_millihertz(), 59940);
        assert_eq!(m[13].refresh_millihertz(), 60000);
        // both say 24 in vrefresh
        assert_eq!(m[6].vrefresh, m[7].vrefresh);
        assert_eq!(m[7].period_us(), 41708);
        assert_eq!(m[0].period_us(), 16667);
    }

    #[test]
    fn tells_23976_from_24() {
        let m = tv_modes();
        assert_eq!(
            choose(&m, R23976),
            ModeChoice {
                index: 7,
                kind: ModeMatch::Exact
            }
        );
        assert_eq!(
            choose(&m, R24),
            ModeChoice {
                index: 6,
                kind: ModeMatch::Exact
            }
        );
    }

    #[test]
    fn tells_5994_from_60() {
        let m = tv_modes();
        assert_eq!(
            choose(&m, R5994),
            ModeChoice {
                index: 1,
                kind: ModeMatch::Exact
            }
        );
        assert_eq!(
            choose(&m, R60),
            ModeChoice {
                index: 0,
                kind: ModeMatch::Exact
            }
        );
    }

    #[test]
    fn every_milestone_rate_has_its_mode() {
        let m = tv_modes();
        assert_eq!(choose(&m, R25).index, 5);
        assert_eq!(choose(&m, R50).index, 2);
        assert_eq!(choose(&m, R2997).index, 4);
    }

    #[test]
    fn multiples_when_the_rate_is_missing() {
        // a TV without 2160p25 and 2160p29.97
        let m: Vec<_> = tv_modes()
            .into_iter()
            .enumerate()
            .filter(|(i, _)| *i != 5 && *i != 4)
            .map(|(_, m)| m)
            .collect();
        let c = choose(&m, R25);
        assert_eq!(c.kind, ModeMatch::Multiple(2));
        assert_eq!(m[c.index].refresh_millihertz(), 50000);
        let c = choose(&m, R2997);
        assert_eq!(c.kind, ModeMatch::Multiple(2));
        assert_eq!(m[c.index].refresh_millihertz(), 59940);
        assert_eq!(c.kind.cadence(), Some(2));
    }

    #[test]
    fn other_size_when_the_ui_size_lacks_the_rate() {
        // a TV with 2160p60/59.94/50 only, but 1080p24 and 1080p23.976
        let m: Vec<_> = tv_modes()
            .into_iter()
            .enumerate()
            .filter(|(i, _)| *i <= 2 || *i >= 8)
            .map(|(_, m)| m)
            .collect();
        let c = choose(&m, R23976);
        assert_eq!(c.kind, ModeMatch::OtherSize);
        assert_eq!(
            (m[c.index].hdisplay, m[c.index].refresh_millihertz()),
            (1920, 23976)
        );
        // 25 fps: 2160p50 is a same-size multiple, which comes first
        let c = choose(&m, R25);
        assert_eq!(c.kind, ModeMatch::Multiple(2));
        assert_eq!(m[c.index].hdisplay, 3840);
    }

    #[test]
    fn no_match_keeps_the_ui_mode() {
        let m = vec![tv_modes()[0].clone(), tv_modes()[2].clone()];
        assert_eq!(
            choose(&m, R23976),
            ModeChoice {
                index: 0,
                kind: ModeMatch::None
            }
        );
        assert_eq!(
            choose(&m, FrameRate::default()),
            ModeChoice {
                index: 0,
                kind: ModeMatch::None
            }
        );
        let strict = ModePolicy {
            max_multiple: 1,
            allow_other_size: false,
            ..Default::default()
        };
        assert_eq!(choose_mode(&m, 0, R25, &strict).kind, ModeMatch::None);
        assert_eq!(ModeMatch::None.cadence(), None);
    }

    #[test]
    fn interlaced_modes_are_never_chosen() {
        // only 1080i60 matches 29.97*2 in another size... it must not be picked
        let m = vec![tv_modes()[2].clone(), tv_modes()[13].clone()];
        assert_eq!(choose(&m, R60).kind, ModeMatch::None);
    }

    #[test]
    fn the_ui_mode_wins_among_equals() {
        let mut m = tv_modes();
        m.push(m[7].clone()); // a duplicate of 2160p23.976 at index 15
        assert_eq!(
            choose_mode(&m, 15, R23976, &ModePolicy::default()).index,
            15
        );
        assert_eq!(choose_mode(&m, 0, R23976, &ModePolicy::default()).index, 7);
    }

    #[test]
    fn an_out_of_range_ui_index_is_no_match() {
        assert_eq!(
            choose_mode(&tv_modes(), 99, R24, &ModePolicy::default()).kind,
            ModeMatch::None
        );
    }

    #[test]
    fn frame_rate_helpers() {
        assert_eq!(R23976.frame_us(), 41708);
        assert_eq!(R60.frame_us(), 16667);
        assert_eq!(FrameRate::default().frame_us(), 0);
        assert_eq!(R23976.to_string(), "23.976 (24000/1001)");
    }

    #[test]
    fn fit_keeps_the_aspect() {
        // 1080p on 2160p: full screen
        assert_eq!(
            fit_rect(1920, 1080, (1, 1), 3840, 2160),
            Rect {
                x: 0,
                y: 0,
                w: 3840,
                h: 2160
            }
        );
        // scope 3840x1600 on 2160p: bars top and bottom
        assert_eq!(
            fit_rect(3840, 1600, (0, 0), 3840, 2160),
            Rect {
                x: 0,
                y: 280,
                w: 3840,
                h: 1600
            }
        );
        // 4:3 on 16:9: pillar box
        assert_eq!(
            fit_rect(1440, 1080, (1, 1), 1920, 1080),
            Rect {
                x: 240,
                y: 0,
                w: 1440,
                h: 1080
            }
        );
        // anamorphic DVD 720x576 with 64:45 = 16:9
        assert_eq!(
            fit_rect(720, 576, (64, 45), 1920, 1080),
            Rect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080
            }
        );
        // 4096 wide on 3840: odd results rounded to even
        let r = fit_rect(4096, 2160, (1, 1), 3840, 2160);
        assert_eq!((r.w, r.h % 2, r.y % 2), (3840, 0, 0));
        assert_eq!(
            fit_rect(0, 0, (1, 1), 1920, 1080),
            Rect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080
            }
        );
    }
}
