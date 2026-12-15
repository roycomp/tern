// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Choosing a display mode for a frame rate and a picture size, and where the picture goes on
//! it.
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
/// `DRM_MODE_FLAG_3D_MASK`: a stereo layout. The kernel lists such modes only to a client
/// that set `DRM_CLIENT_CAP_STEREO_3D` (Tern doesn't), so none should come; they are never
/// chosen or offered all the same.
pub const FLAG_3D_MASK: u32 = 0x1f << 14;
/// `DRM_MODE_FLAG_PIC_AR_MASK`: the picture aspect of a CTA mode. An atomic client sees it
/// (`DRM_CLIENT_CAP_ATOMIC` sets `aspect_ratio_allowed`), so a TV that lists a timing both as
/// 16:9 and as 64:27 shows it twice; values 3 (64:27) and 4 (256:135) are the wide ones.
pub const FLAG_PIC_AR_MASK: u32 = 0x0f << 19;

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

    pub fn stereo(&self) -> bool {
        self.flags & FLAG_3D_MASK != 0
    }

    /// The timing says its picture is 64:27 or 256:135 (the TV would stretch a 16:9
    /// picture): among timings of one size and rate, the others are taken first.
    pub fn wide_aspect(&self) -> bool {
        (self.flags & FLAG_PIC_AR_MASK) >> 19 >= 3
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

/// A mode as a person picks it: its size and refresh rate (to the millihertz), without the
/// timing details. Two timings of the same size and rate (a CEA mode and a detailed one) are
/// one key; 23.976 and 24 Hz are two. Written `3840x2160@23.976` in the settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModeKey {
    pub width: u16,
    pub height: u16,
    pub millihertz: u32,
}

impl ModeKey {
    /// The key of a progressive mode with a known refresh rate; `None` for others (never
    /// chosen, so never offered).
    pub fn of(m: &ModeTiming) -> Option<ModeKey> {
        let millihertz = m.refresh_millihertz();
        (!m.interlaced() && !m.stereo() && millihertz > 0).then_some(ModeKey {
            width: m.hdisplay,
            height: m.vdisplay,
            millihertz,
        })
    }

    /// Reads `3840x2160@23.976` (the rate with up to three decimals).
    pub fn parse(text: &str) -> Option<ModeKey> {
        let (size, rate) = text.trim().split_once('@')?;
        let (width, height) = parse_size(size)?;
        let millihertz = parse_rate(rate)?;
        Some(ModeKey {
            width,
            height,
            millihertz,
        })
    }

    /// `3840x2160`, as the resolution setting stores it.
    pub fn size_text(&self) -> String {
        format!("{}x{}", self.width, self.height)
    }

    /// `23.976`, as the refresh rate setting stores it.
    pub fn rate_text(&self) -> String {
        format!("{}.{:03}", self.millihertz / 1000, self.millihertz % 1000)
    }

    /// `23.976 Hz`, `59.94 Hz`, `60 Hz`: for people.
    pub fn rate_label(&self) -> String {
        let text = self.rate_text();
        let text = text.trim_end_matches('0').trim_end_matches('.');
        format!("{text} Hz")
    }

    /// `3840×2160 @ 23.976 Hz`.
    pub fn label(&self) -> String {
        format!("{}×{} @ {}", self.width, self.height, self.rate_label())
    }

    pub fn same_size(&self, other: &ModeKey) -> bool {
        self.width == other.width && self.height == other.height
    }
}

impl fmt::Display for ModeKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.size_text(), self.rate_text())
    }
}

/// Reads `3840x2160`.
pub fn parse_size(text: &str) -> Option<(u16, u16)> {
    let (w, h) = text.trim().split_once('x')?;
    let w: u16 = w.parse().ok()?;
    let h: u16 = h.parse().ok()?;
    (w > 0 && h > 0).then_some((w, h))
}

/// Reads a refresh rate in Hz with up to three decimals (`60`, `59.94`, `23.976`) as
/// millihertz.
pub fn parse_rate(text: &str) -> Option<u32> {
    let text = text.trim();
    let (whole, frac) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty() || frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let whole: u32 = whole.parse().ok()?;
    let frac: u32 = if frac.is_empty() {
        0
    } else {
        format!("{frac:0<3}").parse().ok()?
    };
    let mhz = whole.checked_mul(1000)?.checked_add(frac)?;
    (mhz > 0 && mhz <= 1_000_000).then_some(mhz)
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
    /// The content's resolution ([`content_size`]), another than the UI mode's, with refresh
    /// equal to the frame rate.
    ContentSize,
    /// The content's resolution, refresh a multiple of the frame rate.
    ContentSizeMultiple(u32),
    /// The content's resolution at the UI mode's refresh rate, which is no multiple of the
    /// frame rate ([`choose_size_only`]: resolution matching with the refresh rate left
    /// alone); frames are dropped or repeated to follow the clock.
    SizeOnly,
    /// Nothing fits: the UI mode stays, and frames are dropped or repeated to follow the clock.
    None,
}

impl ModeMatch {
    /// Refreshes per frame when the cadence is locked, `None` when it is not.
    pub fn cadence(&self) -> Option<u32> {
        match self {
            ModeMatch::Exact | ModeMatch::OtherSize | ModeMatch::ContentSize => Some(1),
            ModeMatch::Multiple(n)
            | ModeMatch::OtherSizeMultiple(n)
            | ModeMatch::ContentSizeMultiple(n) => Some(*n),
            ModeMatch::SizeOnly | ModeMatch::None => None,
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
            ModeMatch::ContentSize => f.write_str("exact, content size"),
            ModeMatch::ContentSizeMultiple(n) => write!(f, "{n}x, content size"),
            ModeMatch::SizeOnly => f.write_str("content size, refresh rate kept"),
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
    /// Whether the content's resolution ([`content_size`]) is looked for first.
    pub match_resolution: bool,
    /// Modes switched off in the settings: never chosen. When that leaves nothing that
    /// fits, the UI mode stays (as [`ModeMatch::None`]), whether or not it is among them.
    pub excluded: Vec<ModeKey>,
}

impl Default for ModePolicy {
    fn default() -> Self {
        Self {
            tolerance_ppm: 500,
            max_multiple: 4,
            allow_other_size: true,
            match_resolution: true,
            excluded: Vec::new(),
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

/// The resolutions a mode is chosen at to match the content, smallest first: 16:9, and
/// 4096x2160 (DCI) only for content wider than 3840.
pub const CONTENT_SIZES: [(u16, u16); 4] = [(1280, 720), (1920, 1080), (3840, 2160), (4096, 2160)];

/// The smallest of [`CONTENT_SIZES`] that the sink has a progressive mode at and that covers a
/// picture of `width` x `height` (the stream's picture size, not the decoder's padded one: a
/// cropped 1920x800 film is 1080p, 3840x1600 is 2160p). `None` when the size is unknown or
/// nothing covers it.
pub fn content_size(modes: &[ModeTiming], width: u32, height: u32) -> Option<(u16, u16)> {
    if width == 0 || height == 0 {
        return None;
    }
    CONTENT_SIZES
        .iter()
        .copied()
        .filter(|&(w, _)| w != 4096 || width > 3840)
        .filter(|&(w, h)| u32::from(w) >= width && u32::from(h) >= height)
        .find(|&(w, h)| {
            modes.iter().any(|m| {
                !m.interlaced()
                    && !m.stereo()
                    && m.refresh().is_some()
                    && m.hdisplay == w
                    && m.vdisplay == h
            })
        })
}

/// Which modes a pick looks at.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sizes {
    /// The UI mode's size.
    Ui,
    /// Any other size, the largest first.
    Other,
    /// This size.
    Exactly(u16, u16),
}

/// Chooses the mode for content at `rate` whose picture is `size` (width, height; 0 when
/// unknown), given the connector's modes and the index of the UI mode (the one in use before
/// playback).
///
/// With `match_resolution` and a [`content_size`] for the picture:
/// 1. that size, refresh equal to the frame rate;
/// 2. an exact rate as below (steps 1 and 3): the rate's exactness outranks the size;
/// 3. that size, refresh 2, 3 ... `max_multiple` times the frame rate;
/// 4. as below.
///
/// Every whole multiple shows each frame the same number of times, so among multiples the
/// size wins: the content's size at 3 or 4 times the rate is taken before the UI mode's size
/// at 2 times.
///
/// Otherwise (and when the content's size has no mode at the rate):
/// 1. the UI mode's size, refresh equal to the frame rate;
/// 2. the UI mode's size, refresh 2, 3 ... `max_multiple` times the frame rate;
/// 3. another size with an exact rate (the largest), then with a multiple;
/// 4. the UI mode itself, as "no match".
///
/// Interlaced modes are never chosen, nor modes the policy excludes (the settings' allowed
/// modes). Among equal candidates the UI mode itself, then the connector's preferred mode,
/// then the first listed wins.
pub fn choose_mode(
    modes: &[ModeTiming],
    ui: usize,
    rate: FrameRate,
    size: (u32, u32),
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
    let usable = |m: &ModeTiming| usable(m, policy);

    let pick = |sizes: Sizes, multiple: u32| -> Option<usize> {
        let mut best: Option<(usize, (bool, bool, bool, u64))> = None;
        for (i, m) in modes.iter().enumerate() {
            let in_set = match sizes {
                Sizes::Ui => m.same_size(ui_mode),
                Sizes::Other => !m.same_size(ui_mode),
                Sizes::Exactly(w, h) => m.hdisplay == w && m.vdisplay == h,
            };
            if !usable(m) || !in_set {
                continue;
            }
            if !refresh_matches(m, rate, multiple, policy.tolerance_ppm) {
                continue;
            }
            let area = u64::from(m.hdisplay) * u64::from(m.vdisplay);
            let rank = (i == ui, m.preferred(), !m.wide_aspect(), area);
            let better = match best {
                None => true,
                Some((_, b)) => {
                    // larger area first for other sizes; then the UI mode; then preferred;
                    // then a 16:9 (or unsaid) aspect over a wide one
                    if sizes == Sizes::Other {
                        (rank.3, rank.0, rank.1, rank.2) > (b.3, b.0, b.1, b.2)
                    } else {
                        (rank.0, rank.1, rank.2) > (b.0, b.1, b.2)
                    }
                }
            };
            if better {
                best = Some((i, rank));
            }
        }
        best.map(|(i, _)| i)
    };

    // the order by rate alone, without the content's size
    let by_rate = || -> ModeChoice {
        if let Some(i) = pick(Sizes::Ui, 1) {
            return ModeChoice {
                index: i,
                kind: ModeMatch::Exact,
            };
        }
        for n in 2..=max_multiple {
            if let Some(i) = pick(Sizes::Ui, n) {
                return ModeChoice {
                    index: i,
                    kind: ModeMatch::Multiple(n),
                };
            }
        }
        if policy.allow_other_size {
            if let Some(i) = pick(Sizes::Other, 1) {
                return ModeChoice {
                    index: i,
                    kind: ModeMatch::OtherSize,
                };
            }
            for n in 2..=max_multiple {
                if let Some(i) = pick(Sizes::Other, n) {
                    return ModeChoice {
                        index: i,
                        kind: ModeMatch::OtherSizeMultiple(n),
                    };
                }
            }
        }
        none
    };

    let target = if policy.match_resolution {
        content_size(modes, size.0, size.1)
    } else {
        None
    };
    let Some((w, h)) = target else {
        return by_rate();
    };
    let is_ui_size = ui_mode.hdisplay == w && ui_mode.vdisplay == h;
    if let Some(i) = pick(Sizes::Exactly(w, h), 1) {
        return ModeChoice {
            index: i,
            kind: if is_ui_size {
                ModeMatch::Exact
            } else {
                ModeMatch::ContentSize
            },
        };
    }
    let fallback = by_rate();
    if fallback.kind.cadence() == Some(1) {
        return fallback;
    }
    for n in 2..=max_multiple {
        if let Some(i) = pick(Sizes::Exactly(w, h), n) {
            return ModeChoice {
                index: i,
                kind: if is_ui_size {
                    ModeMatch::Multiple(n)
                } else {
                    ModeMatch::ContentSizeMultiple(n)
                },
            };
        }
    }
    fallback
}

/// Whether the choice may take `m`: progressive, not stereo, a known refresh rate, not
/// switched off in the settings.
fn usable(m: &ModeTiming, policy: &ModePolicy) -> bool {
    !m.interlaced()
        && !m.stereo()
        && m.refresh().is_some()
        && ModeKey::of(m).is_none_or(|k| !policy.excluded.contains(&k))
}

/// How a mode shows `rate`: its refresh as 1 to `max_multiple` times the frame rate (the
/// UI mode's `Exact`/`Multiple`), else `None`.
fn cadence_in(m: &ModeTiming, rate: FrameRate, policy: &ModePolicy) -> ModeMatch {
    if !rate.is_known() {
        return ModeMatch::None;
    }
    (1..=policy.max_multiple.max(1))
        .find(|&n| refresh_matches(m, rate, n, policy.tolerance_ppm))
        .map_or(ModeMatch::None, |n| {
            if n == 1 {
                ModeMatch::Exact
            } else {
                ModeMatch::Multiple(n)
            }
        })
}

/// The mode while "Adjust refresh rate" is off: the refresh rate stays the UI mode's. With
/// `policy.match_resolution`, the content's size ([`content_size`]) at that same refresh
/// rate, when the sink has it, usable and not the UI mode's size; else the UI mode. The
/// kind says how the frames fit the refresh (`Exact`, `Multiple`, `ContentSize`,
/// `ContentSizeMultiple`, `SizeOnly`, `None`), for the schedule's cadence.
///
/// "Match resolution" thus works on its own: the TV scales a 1080p film itself on a 2160p60
/// UI (1080p60), without the rate change that "Adjust refresh rate" would add.
pub fn choose_size_only(
    modes: &[ModeTiming],
    ui: usize,
    rate: FrameRate,
    size: (u32, u32),
    policy: &ModePolicy,
) -> ModeChoice {
    let Some(ui_mode) = modes.get(ui) else {
        return ModeChoice {
            index: ui,
            kind: ModeMatch::None,
        };
    };
    let stay = ModeChoice {
        index: ui,
        kind: cadence_in(ui_mode, rate, policy),
    };
    let target = if policy.match_resolution {
        content_size(modes, size.0, size.1)
    } else {
        None
    };
    let Some((w, h)) = target else {
        return stay;
    };
    if ui_mode.hdisplay == w && ui_mode.vdisplay == h {
        return stay;
    }
    let Some(ui_rate) = ui_mode.refresh() else {
        return stay;
    };
    // the same refresh as the UI mode: within the tolerance, as a film's rate is matched
    let same_rate = |m: &ModeTiming| {
        m.refresh().is_some_and(|(num, den)| {
            let lhs = u128::from(num) * u128::from(ui_rate.1);
            let rhs = u128::from(ui_rate.0) * u128::from(den);
            lhs.abs_diff(rhs) * 1_000_000 <= rhs * u128::from(policy.tolerance_ppm)
        })
    };
    let found = modes
        .iter()
        .enumerate()
        .filter(|(_, m)| m.hdisplay == w && m.vdisplay == h && usable(m, policy) && same_rate(m))
        .max_by_key(|(i, m)| (m.preferred(), !m.wide_aspect(), std::cmp::Reverse(*i)));
    let Some((index, m)) = found else {
        return stay;
    };
    let kind = match cadence_in(m, rate, policy) {
        ModeMatch::Exact => ModeMatch::ContentSize,
        ModeMatch::Multiple(n) => ModeMatch::ContentSizeMultiple(n),
        _ => ModeMatch::SizeOnly,
    };
    ModeChoice { index, kind }
}

/// The UI mode among a connector's `modes` for the settings' choice (`wish`; none while the
/// Video group's Auto is on): a mode whose [`ModeKey`] is the wish (of several timings, the
/// preferred one, then one not of a wide aspect, then the first listed), else Auto's UI mode
/// ([`auto_ui_index`]). `None` when there are no modes; else the index and whether the wish
/// was found.
pub fn ui_mode_for(modes: &[ModeTiming], wish: Option<ModeKey>) -> Option<(usize, bool)> {
    if modes.is_empty() {
        return None;
    }
    if let Some(k) = wish
        && let Some(i) = index_of_key(modes, k)
    {
        return Some((i, true));
    }
    Some((auto_ui_index(modes), false))
}

/// The timing among `modes` whose key is `k`: of several, the preferred one, then one not of
/// a wide aspect, then the first listed.
fn index_of_key(modes: &[ModeTiming], k: ModeKey) -> Option<usize> {
    modes
        .iter()
        .enumerate()
        .filter(|(_, m)| ModeKey::of(m) == Some(k))
        .max_by_key(|(i, m)| (m.preferred(), !m.wide_aspect(), std::cmp::Reverse(*i)))
        .map(|(i, _)| i)
}

/// The largest UI mode the Video group's Auto takes (ADR-0010): 1920x1080 at 60 Hz. A larger
/// size or a faster rate is the UI mode only when chosen with Auto off; a file's own mode
/// (`choose_mode`, `choose_size_only`) is never held to it.
pub const AUTO_UI_CAP: ModeKey = ModeKey {
    width: 1920,
    height: 1080,
    millihertz: 60_000,
};

impl ModeKey {
    /// Whether Auto may take it as the UI mode: no wider, no taller and no faster than
    /// [`AUTO_UI_CAP`] (59.94 Hz is within it, 60.001 Hz is not).
    pub fn within_auto_cap(&self) -> bool {
        self.width <= AUTO_UI_CAP.width
            && self.height <= AUTO_UI_CAP.height
            && self.millihertz <= AUTO_UI_CAP.millihertz
    }
}

/// Auto's UI mode among the modes a TV offers (`keys`, its `preferred` one): of those within
/// [`AUTO_UI_CAP`], the largest (by area, then height), then the fastest; so 1080p60 when
/// offered, else 1080p at its highest rate up to 60 Hz, else the largest smaller size. With
/// none within the cap (a TV listing only 2160p or 120 Hz modes), the TV's preferred mode,
/// else the first. `None` only when there are no keys.
pub fn auto_ui_key(keys: &[ModeKey], preferred: Option<ModeKey>) -> Option<ModeKey> {
    keys.iter()
        .filter(|k| k.within_auto_cap())
        .max_by_key(|k| {
            let area = u32::from(k.width) * u32::from(k.height);
            (area, k.height, k.millihertz)
        })
        .copied()
        .or(preferred)
        .or_else(|| keys.first().copied())
}

/// Auto's UI mode among a connector's `modes` ([`auto_ui_key`] over their keys: progressive,
/// not stereo, a known rate), as an index: of several timings of that key, the preferred
/// one, then one not of a wide aspect, then the first listed. With no mode within the cap,
/// the sink's preferred mode ([`preferred_index`]); 0 when empty.
pub fn auto_ui_index(modes: &[ModeTiming]) -> usize {
    let keys: Vec<ModeKey> = modes.iter().filter_map(ModeKey::of).collect();
    keys.iter()
        .any(ModeKey::within_auto_cap)
        .then(|| auto_ui_key(&keys, None))
        .flatten()
        .and_then(|k| index_of_key(modes, k))
        .unwrap_or_else(|| preferred_index(modes))
}

/// The sink's preferred mode (the first so flagged), else the first listed; 0 when empty.
pub fn preferred_index(modes: &[ModeTiming]) -> usize {
    modes.iter().position(|m| m.preferred()).unwrap_or(0)
}

/// What the display made of the UI mode the settings ask for (`Prefs::ui_mode`), for the
/// settings screen and the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiModeOutcome {
    /// None asked for (the Video group's Auto is on): Auto's UI mode ([`auto_ui_index`]: the
    /// best the TV offers up to 1080p60).
    Auto,
    /// The chosen mode is the UI mode (on screen now, or after the file playing).
    Applied(ModeKey),
    /// The connected TV doesn't list it: the UI uses `used`, Auto's UI mode.
    NotOffered {
        wanted: ModeKey,
        used: Option<ModeKey>,
    },
    /// The switch to it was refused (by the kernel, so the TV can't take it from the Pi):
    /// the screen stays in `kept`.
    Refused {
        wanted: ModeKey,
        kept: Option<ModeKey>,
    },
}

impl UiModeOutcome {
    /// The mode it is about, when one was asked for.
    pub fn wanted(&self) -> Option<ModeKey> {
        match *self {
            UiModeOutcome::Auto => None,
            UiModeOutcome::Applied(k) => Some(k),
            UiModeOutcome::NotOffered { wanted, .. } | UiModeOutcome::Refused { wanted, .. } => {
                Some(wanted)
            }
        }
    }
}

impl fmt::Display for UiModeOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let or_unknown = |k: &Option<ModeKey>| k.map_or("an unknown mode".into(), |k| k.label());
        match self {
            UiModeOutcome::Auto => f.write_str("Auto's mode (the TV's best up to 1080p60)"),
            UiModeOutcome::Applied(k) => write!(f, "{} as chosen", k.label()),
            UiModeOutcome::NotOffered { wanted, used } => write!(
                f,
                "{} is not offered by this TV: Auto's mode {} instead",
                wanted.label(),
                or_unknown(used)
            ),
            UiModeOutcome::Refused { wanted, kept } => write!(
                f,
                "the switch to {} was refused: the screen stays in {}",
                wanted.label(),
                or_unknown(kept)
            ),
        }
    }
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

    /// Without the content's size: the rate alone decides.
    fn choose(modes: &[ModeTiming], rate: FrameRate) -> ModeChoice {
        choose_mode(modes, 0, rate, (0, 0), &ModePolicy::default())
    }

    fn choose_sized(modes: &[ModeTiming], rate: FrameRate, w: u32, h: u32) -> ModeChoice {
        choose_mode(modes, 0, rate, (w, h), &ModePolicy::default())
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
        assert_eq!(
            choose_mode(&m, 0, R25, (0, 0), &strict).kind,
            ModeMatch::None
        );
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
            choose_mode(&m, 15, R23976, (0, 0), &ModePolicy::default()).index,
            15
        );
        assert_eq!(
            choose_mode(&m, 0, R23976, (0, 0), &ModePolicy::default()).index,
            7
        );
    }

    #[test]
    fn an_out_of_range_ui_index_is_no_match() {
        assert_eq!(
            choose_mode(&tv_modes(), 99, R24, (1920, 1080), &ModePolicy::default()).kind,
            ModeMatch::None
        );
    }

    #[test]
    fn content_sizes_cover_the_picture() {
        let m = tv_modes();
        assert_eq!(content_size(&m, 1920, 1080), Some((1920, 1080)));
        assert_eq!(content_size(&m, 1920, 800), Some((1920, 1080)));
        assert_eq!(content_size(&m, 1440, 1080), Some((1920, 1080)));
        assert_eq!(content_size(&m, 1921, 1080), Some((3840, 2160)));
        assert_eq!(content_size(&m, 3840, 1600), Some((3840, 2160)));
        assert_eq!(content_size(&m, 3840, 2160), Some((3840, 2160)));
        assert_eq!(content_size(&m, 1280, 720), Some((1280, 720)));
        assert_eq!(content_size(&m, 720, 576), Some((1280, 720)));
        assert_eq!(content_size(&m, 0, 0), None);
        // DCI 4K only where the sink has it, and only for content wider than 3840
        assert_eq!(content_size(&m, 4096, 1716), None);
        let mut dci = m.clone();
        dci.push(cea(4096, 2160, 297000, 5500, 2250, false));
        assert_eq!(content_size(&dci, 4096, 1716), Some((4096, 2160)));
        assert_eq!(content_size(&dci, 3840, 2160), Some((3840, 2160)));
        // 1080 only as 1080i: not a size to match
        let no_1080p: Vec<_> = m
            .iter()
            .filter(|x| x.hdisplay != 1920 || x.interlaced())
            .cloned()
            .collect();
        assert_eq!(content_size(&no_1080p, 1920, 1080), Some((3840, 2160)));
    }

    #[test]
    fn a_1080p_film_gets_a_1080p_mode() {
        // the Pi on 2026-12-12: a 1920x1080 file at 23.976 went out at 3840x2160@23.976
        let m = tv_modes();
        let c = choose_sized(&m, R23976, 1920, 1080);
        assert_eq!(
            c,
            ModeChoice {
                index: 12,
                kind: ModeMatch::ContentSize
            }
        );
        assert_eq!(c.kind.cadence(), Some(1));
        assert_eq!(c.kind.to_string(), "exact, content size");
        // cropped: what covers it
        assert_eq!(choose_sized(&m, R23976, 1920, 800).index, 12);
        assert_eq!(choose_sized(&m, R24, 1920, 1080).index, 11);
        assert_eq!(choose_sized(&m, R50, 1920, 1080).index, 10);
        assert_eq!(choose_sized(&m, R5994, 1920, 1080).index, 9);
        // 2160p content stays in the UI size, as an exact match
        assert_eq!(
            choose_sized(&m, R23976, 3840, 1600),
            ModeChoice {
                index: 7,
                kind: ModeMatch::Exact
            }
        );
        assert_eq!(choose_sized(&m, R23976, 3840, 2160).index, 7);
        // 720p60 content on 720p60
        assert_eq!(
            choose_sized(&m, R60, 1280, 720),
            ModeChoice {
                index: 14,
                kind: ModeMatch::ContentSize
            }
        );
    }

    #[test]
    fn the_rate_outranks_the_resolution() {
        // 1080p without 23.976: 2160p23.976 (exact) rather than 1080p24 or 1080p59.94
        let m: Vec<_> = tv_modes()
            .into_iter()
            .enumerate()
            .filter(|(i, _)| *i != 12)
            .map(|(_, m)| m)
            .collect();
        let c = choose_sized(&m, R23976, 1920, 1080);
        assert_eq!(c.kind, ModeMatch::Exact);
        assert_eq!(
            (m[c.index].hdisplay, m[c.index].refresh_millihertz()),
            (3840, 23976)
        );
        // 720p59.94 content: no 720p59.94, so 2160p59.94 (exact) over 720p60
        let c = choose_sized(&tv_modes(), R5994, 1280, 720);
        assert_eq!(
            c,
            ModeChoice {
                index: 1,
                kind: ModeMatch::Exact
            }
        );
    }

    #[test]
    fn the_content_size_at_a_multiple_when_no_size_has_the_exact_rate() {
        // PAL DVD (720x576 at 25) on a TV with 720p50 but no 25 Hz mode at all
        let mut m: Vec<_> = tv_modes()
            .into_iter()
            .enumerate()
            .filter(|(i, _)| *i != 5)
            .map(|(_, m)| m)
            .collect();
        m.push(cea(1280, 720, 74250, 1980, 750, false));
        let c = choose_sized(&m, R25, 720, 576);
        assert_eq!(c.kind, ModeMatch::ContentSizeMultiple(2));
        assert_eq!(
            (m[c.index].hdisplay, m[c.index].refresh_millihertz()),
            (1280, 50000)
        );
        assert_eq!(c.kind.cadence(), Some(2));
        // with 2160p25 listed, the exact rate wins over 720p50
        let mut with_25 = tv_modes();
        with_25.push(cea(1280, 720, 74250, 1980, 750, false));
        assert_eq!(choose_sized(&with_25, R25, 720, 576).index, 5);
    }

    #[test]
    fn without_a_covering_size_or_with_matching_off_the_rate_alone_decides() {
        let m = tv_modes();
        // DCI 4K content, the TV has no 4096x2160: as before
        assert_eq!(
            choose_sized(&m, R24, 4096, 2160),
            ModeChoice {
                index: 6,
                kind: ModeMatch::Exact
            }
        );
        let off = ModePolicy {
            match_resolution: false,
            ..Default::default()
        };
        assert_eq!(
            choose_mode(&m, 0, R23976, (1920, 1080), &off),
            ModeChoice {
                index: 7,
                kind: ModeMatch::Exact
            }
        );
        // a 1080p UI mode and 1080p content: plain exact
        let c = choose_mode(&m, 8, R23976, (1920, 1080), &ModePolicy::default());
        assert_eq!(
            c,
            ModeChoice {
                index: 12,
                kind: ModeMatch::Exact
            }
        );
        // a 1080p UI mode and 2160p content: the content's size
        let c = choose_mode(&m, 8, R23976, (3840, 2160), &ModePolicy::default());
        assert_eq!(
            c,
            ModeChoice {
                index: 7,
                kind: ModeMatch::ContentSize
            }
        );
    }

    #[test]
    fn a_mode_switched_off_is_never_chosen() {
        let m = tv_modes();
        let key = |i: usize| ModeKey::of(&m[i]).expect("a progressive mode");
        // 2160p23.976 off: 1080p23.976 (another size, exact) instead
        let p = ModePolicy {
            excluded: vec![key(7)],
            ..Default::default()
        };
        assert_eq!(
            choose_mode(&m, 0, R23976, (0, 0), &p),
            ModeChoice {
                index: 12,
                kind: ModeMatch::OtherSize
            }
        );
        // content-size 1080p23.976 off too: 2160p at a multiple is gone (none); the UI size's
        // other multiples (2x 47.95 doesn't exist) don't fit; the UI mode stays
        let p = ModePolicy {
            excluded: vec![key(7), key(12)],
            ..Default::default()
        };
        assert_eq!(
            choose_mode(&m, 0, R23976, (1920, 1080), &p),
            ModeChoice {
                index: 0,
                kind: ModeMatch::None
            }
        );
        // the UI mode itself off: it is still where nothing else fits, never an error
        let p = ModePolicy {
            excluded: m.iter().filter_map(ModeKey::of).collect(),
            ..Default::default()
        };
        assert_eq!(
            choose_mode(&m, 0, R24, (3840, 2160), &p),
            ModeChoice {
                index: 0,
                kind: ModeMatch::None
            }
        );
        // 50 Hz off: 25 fps goes to 2160p25 instead of 2x
        let p = ModePolicy {
            excluded: vec![key(2)],
            ..Default::default()
        };
        assert_eq!(choose_mode(&m, 0, R25, (0, 0), &p).index, 5);
    }

    /// "Adjust refresh rate" off, "Match resolution" on: the content's size at the UI
    /// mode's rate, or the UI mode; the kind gives the cadence.
    #[test]
    fn resolution_matching_alone_keeps_the_refresh_rate() {
        let m = tv_modes();
        let p = ModePolicy::default();
        // a 1080p film on the 2160p60 UI: 1080p60, the rate kept (23.976 isn't a multiple)
        assert_eq!(
            choose_size_only(&m, 0, R23976, (1920, 1080), &p),
            ModeChoice {
                index: 8,
                kind: ModeMatch::SizeOnly
            }
        );
        // 30 fps and 60 fps 1080p video at 60 Hz: a locked cadence
        assert_eq!(
            choose_size_only(&m, 0, R60, (1920, 1080), &p).kind,
            ModeMatch::ContentSize
        );
        assert_eq!(
            choose_size_only(&m, 0, FrameRate::new(30, 1), (1920, 1080), &p).kind,
            ModeMatch::ContentSizeMultiple(2)
        );
        // the 50 Hz UI keeps 50 Hz: 1080p50, and 25 fps is shown twice
        assert_eq!(
            choose_size_only(&m, 2, R25, (1920, 1080), &p),
            ModeChoice {
                index: 10,
                kind: ModeMatch::ContentSizeMultiple(2)
            }
        );
        // a 720p film: 720p60
        assert_eq!(choose_size_only(&m, 0, R23976, (1280, 720), &p).index, 14);
        // 2160p content, or matching off: the UI mode, with its own cadence
        assert_eq!(
            choose_size_only(&m, 0, R60, (3840, 2160), &p),
            ModeChoice {
                index: 0,
                kind: ModeMatch::Exact
            }
        );
        let off = ModePolicy {
            match_resolution: false,
            ..ModePolicy::default()
        };
        assert_eq!(
            choose_size_only(&m, 0, FrameRate::new(30, 1), (1920, 1080), &off),
            ModeChoice {
                index: 0,
                kind: ModeMatch::Multiple(2)
            }
        );
        assert_eq!(
            choose_size_only(&m, 0, R23976, (1920, 1080), &off).kind,
            ModeMatch::None
        );
        // the content's size without the UI's rate (59.94 UI, no 1080p59.94 here), or that
        // mode switched off: the UI mode
        let no_5994: Vec<ModeTiming> = m
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != 9)
            .map(|(_, x)| x.clone())
            .collect();
        assert_eq!(
            choose_size_only(&no_5994, 1, R23976, (1920, 1080), &p).index,
            1
        );
        let excl = ModePolicy {
            excluded: vec![ModeKey::of(&m[8]).expect("1080p60")],
            ..ModePolicy::default()
        };
        assert_eq!(
            choose_size_only(&m, 0, R23976, (1920, 1080), &excl).index,
            0
        );
        // a UI index out of the list: no match, the index as given
        assert_eq!(
            choose_size_only(&m, 99, R23976, (1920, 1080), &p).kind,
            ModeMatch::None
        );
    }

    #[test]
    fn the_ui_mode_is_the_wish_else_auto_s_mode() {
        let m = tv_modes();
        let key = |i: usize| ModeKey::of(&m[i]).expect("a progressive mode");
        // Auto: 1080p60, not the preferred 2160p60
        assert_eq!(ui_mode_for(&m, None), Some((8, false)));
        assert_eq!(ui_mode_for(&m, Some(key(10))), Some((10, true)));
        assert_eq!(ui_mode_for(&m, Some(key(7))), Some((7, true)), "23.976");
        // chosen with Auto off: above the cap too
        assert_eq!(ui_mode_for(&m, Some(key(0))), Some((0, true)));
        // not offered (1080p25), or a size the TV lacks: Auto's mode
        let absent = ModeKey::parse("1920x1080@25").expect("a key");
        assert_eq!(ui_mode_for(&m, Some(absent)), Some((8, false)));
        let absent = ModeKey::parse("2560x1440@60").expect("a key");
        assert_eq!(ui_mode_for(&m, Some(absent)), Some((8, false)));
        // no preferred mode: the same; no modes at all: none
        let plain: Vec<ModeTiming> = m
            .iter()
            .map(|x| ModeTiming {
                type_: 0x40,
                ..x.clone()
            })
            .collect();
        assert_eq!(ui_mode_for(&plain, Some(absent)), Some((8, false)));
        assert_eq!(preferred_index(&plain), 0);
        assert_eq!(ui_mode_for(&[], None), None);
        // one rate listed twice: the 16:9 timing over the 64:27 one, the preferred over both
        let mut twins = m.clone();
        twins.insert(
            8,
            ModeTiming {
                flags: 3 << 19,
                ..m[8].clone()
            },
        );
        assert!(twins[8].wide_aspect() && !twins[9].wide_aspect());
        assert_eq!(ui_mode_for(&twins, Some(key(8))), Some((9, true)));
        twins[8].type_ |= TYPE_PREFERRED;
        assert_eq!(ui_mode_for(&twins, Some(key(8))), Some((8, true)));
    }

    /// Auto's UI mode is held to 1080p60 (ADR-0010): never a larger size or a faster rate,
    /// whatever the TV prefers; below it, 1080p at its fastest rate up to 60 Hz, then the
    /// largest smaller size.
    #[test]
    fn auto_s_ui_mode_is_the_best_up_to_1080p60() {
        // a TV preferring 2160p120 that also offers 1080p120 and 1080p60
        let tv = vec![
            cea(3840, 2160, 1188000, 4400, 2250, true), // 0: 2160p120
            cea(3840, 2160, 594000, 4400, 2250, false), // 1: 2160p60
            cea(1920, 1080, 297000, 2200, 1125, false), // 2: 1080p120
            cea(1920, 1080, 148352, 2200, 1125, false), // 3: 1080p59.94
            cea(1920, 1080, 148500, 2200, 1125, false), // 4: 1080p60
            cea(1280, 720, 74250, 1650, 750, false),    // 5: 720p60
        ];
        assert_eq!(tv[0].refresh_millihertz(), 120_000);
        assert_eq!(tv[2].refresh_millihertz(), 120_000);
        assert_eq!(auto_ui_index(&tv), 4);
        assert_eq!(ui_mode_for(&tv, None), Some((4, false)));
        // the settings page's Auto values come from the keys, to the same mode
        let keys: Vec<ModeKey> = tv.iter().filter_map(ModeKey::of).collect();
        assert_eq!(auto_ui_key(&keys, ModeKey::of(&tv[0])), ModeKey::of(&tv[4]));
        // chosen with Auto off, 2160p120 is the UI mode
        let k120 = ModeKey::of(&tv[0]);
        assert_eq!(ui_mode_for(&tv, k120), Some((0, true)));
        // a TV with 720p only: its 720p60, not its 720p50 nor 576p50
        let hd_ready = vec![
            cea(1280, 720, 74250, 1980, 750, false), // 720p50
            cea(720, 576, 27000, 864, 625, false),   // 576p50
            cea(1280, 720, 74250, 1650, 750, true),  // 720p60
        ];
        assert_eq!(auto_ui_index(&hd_ready), 2);
        // a TV with 1080p at 50 Hz and below only: 1080p50, the size before the rate
        let fifty = vec![
            cea(1280, 720, 74250, 1650, 750, true),     // 720p60
            cea(1920, 1080, 74250, 2750, 1125, false),  // 1080p24
            cea(1920, 1080, 148500, 2640, 1125, false), // 1080p50
        ];
        assert_eq!(auto_ui_index(&fifty), 2);
        let keys: Vec<ModeKey> = fifty.iter().filter_map(ModeKey::of).collect();
        assert_eq!(
            auto_ui_key(&keys, None).map(|k| k.to_string()).as_deref(),
            Some("1920x1080@50.000")
        );
        // 1080i60 is never taken: 720p60 over it
        let interlaced = vec![
            ModeTiming {
                flags: FLAG_INTERLACE,
                ..cea(1920, 1080, 74250, 2200, 1125, true)
            },
            cea(1280, 720, 74250, 1650, 750, false),
        ];
        assert_eq!(auto_ui_index(&interlaced), 1);
        // nothing within the cap: the TV's preferred mode, else the first
        let uhd = vec![
            cea(3840, 2160, 594000, 4400, 2250, false),
            cea(3840, 2160, 1188000, 4400, 2250, true),
        ];
        assert_eq!(auto_ui_index(&uhd), 1);
        let keys: Vec<ModeKey> = uhd.iter().filter_map(ModeKey::of).collect();
        assert_eq!(auto_ui_key(&keys, None), keys.first().copied());
        assert_eq!(auto_ui_key(&[], None), None);
        // the cap's edges
        assert!(AUTO_UI_CAP.within_auto_cap());
        let over = |w, h, millihertz| {
            !ModeKey {
                width: w,
                height: h,
                millihertz,
            }
            .within_auto_cap()
        };
        assert!(over(1920, 1080, 60_001) && over(2560, 1080, 60_000) && over(1920, 1200, 60_000));
        assert!(!over(1920, 1080, 59_940) && !over(1680, 1050, 60_000));
    }

    /// Playback is not held to Auto's cap: from the 1080p60 UI mode Auto takes on a 4K TV, a
    /// film still gets its exact mode by the same rules (its size, its rate: 23.976 is not
    /// 24), and with the refresh rate not adjusted, its size at the UI mode's rate.
    #[test]
    fn playback_modes_are_not_held_to_auto_s_cap() {
        let m = tv_modes();
        let ui = auto_ui_index(&m);
        assert_eq!(ui, 8, "1080p60, the TV preferring 2160p60");
        let p = ModePolicy::default();
        let film = |rate, w, h| {
            let c = choose_mode(&m, ui, rate, (w, h), &p);
            (c.index, c.kind)
        };
        assert_eq!(film(R23976, 3840, 2160), (7, ModeMatch::ContentSize));
        assert_eq!(film(R24, 3840, 2160), (6, ModeMatch::ContentSize));
        assert_eq!(film(R50, 3840, 2160), (2, ModeMatch::ContentSize));
        assert_eq!(film(R5994, 3840, 2160), (1, ModeMatch::ContentSize));
        assert_eq!(film(R60, 3840, 2160), (0, ModeMatch::ContentSize));
        assert_eq!(film(R23976, 1920, 1080), (12, ModeMatch::Exact));
        assert_eq!(film(R25, 1920, 1080), (10, ModeMatch::Multiple(2)));
        let c = choose_size_only(&m, ui, R60, (3840, 2160), &p);
        assert_eq!((c.index, c.kind), (0, ModeMatch::ContentSize));
        // the same choices as from the TV's preferred 2160p60 before the cap
        for (rate, size) in [
            (R23976, (3840, 2160)),
            (R24, (3840, 2160)),
            (R60, (3840, 2160)),
        ] {
            assert_eq!(
                choose_mode(&m, ui, rate, size, &p).index,
                choose_mode(&m, 0, rate, size, &p).index
            );
        }
    }

    #[test]
    fn stereo_and_wide_aspect_timings_are_passed_over() {
        let mut m = tv_modes();
        // 1080p23.976 as a frame-packed 3D timing first, then as 64:27, then plain
        let film = m[12].clone();
        m.insert(
            8,
            ModeTiming {
                flags: 1 << 14,
                ..film.clone()
            },
        );
        m.insert(
            9,
            ModeTiming {
                flags: 3 << 19,
                ..film.clone()
            },
        );
        assert_eq!(ModeKey::of(&m[8]), None, "stereo");
        assert!(ModeKey::of(&m[9]).is_some());
        let c = choose_mode(&m, 10, R23976, (1920, 1080), &ModePolicy::default());
        assert_eq!(c.index, 14, "the plain 1080p23.976");
        assert_eq!(m[c.index], film);
    }

    #[test]
    fn mode_keys_read_and_write() {
        let m = tv_modes();
        let k = ModeKey::of(&m[7]).expect("2160p23.976");
        assert_eq!(k.to_string(), "3840x2160@23.976");
        assert_eq!(ModeKey::parse("3840x2160@23.976"), Some(k));
        assert_eq!(k.label(), "3840×2160 @ 23.976 Hz");
        assert_eq!(
            ModeKey::of(&m[0]).map(|k| k.rate_label()).as_deref(),
            Some("60 Hz")
        );
        assert_eq!(
            ModeKey::of(&m[1]).map(|k| k.rate_label()).as_deref(),
            Some("59.94 Hz")
        );
        assert_eq!(ModeKey::of(&m[13]), None, "interlaced");
        assert_ne!(ModeKey::of(&m[6]), ModeKey::of(&m[7]), "24 and 23.976");
        assert_eq!(parse_rate("60"), Some(60_000));
        assert_eq!(parse_rate("59.94"), Some(59_940));
        for bad in ["", "x", "1.2345", "-1", "0", ".5", "60.x"] {
            assert_eq!(parse_rate(bad), None, "{bad}");
        }
        assert_eq!(parse_size("1920x1080"), Some((1920, 1080)));
        for bad in ["1920", "0x1080", "1920x", "ax1"] {
            assert_eq!(parse_size(bad), None, "{bad}");
        }
        assert_eq!(ModeKey::parse("1920x1080"), None);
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
