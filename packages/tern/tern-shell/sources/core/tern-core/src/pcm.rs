// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Decoded audio as LPCM over HDMI: which channels, rate and channel order go out for a
//! decoded stream, planned from the sink's ELD before the PCM opens, and the matrix that takes
//! the decoder's channels to the PCM's slots (reorder, and downmix where the sink has fewer
//! speakers). Pure; `tern-media` hands the matrix to libswresample.
//!
//! The kernel decides the layout (sound/soc/codecs/hdmi-codec.c): at `hw_params` it takes, for
//! the PCM's channel count, the first CEA-861 channel allocation (CA) in its ordered list whose
//! speakers the ELD's speaker-allocation byte all has, and refuses the open when none fits
//! ("Not able to map channels to speakers"); the PCM's channel map is then that CA's. vc4 takes
//! even channel counts only (vc4_hdmi.c, `snd_pcm_hw_constraint_step` 2). [`plan`] models that
//! choice so a stream is only ever opened with a count the kernel lays out, and the player reads
//! the map back after the open ([`order_from_alsa`]), which wins over the model.
//!
//! Mix levels (Tern's choice, ITU-R BS.775 and Dolby's stereo downmix): a missing centre goes
//! to both fronts at -3 dB, missing surrounds to their front at -3 dB, missing back surrounds
//! to their surround at -3 dB, a missing back centre to both surrounds at -3 dB; LFE is
//! dropped when the sink has no LFE (BS.775 and Dolby leave it out of a downmix: it is an
//! effects channel, and adding it is what clips). The whole matrix is then scaled so no output
//! can exceed full scale (the sum of each row's gains at most 1), which leaves a plain reorder
//! untouched (bit-exact) and makes a 5.1 to 2.0 downmix 7.7 dB quieter, never clipped. Mono
//! goes to both fronts at -3 dB.

use std::fmt;

use crate::iec61937::{self, Eld, PI5_RATES};

/// The HDMI (CTA-861) speaker positions, as the kernel's hdmi-codec.c names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Speaker {
    Fl,
    Fc,
    Fr,
    Flc,
    Frc,
    /// Rear left: the surround left of 5.1 (FFmpeg's side left, or back left in 5.1(back)).
    Rl,
    Rc,
    Rr,
    /// Rear left centre: the back surround left of 7.1 (FFmpeg's back left there).
    Rlc,
    Rrc,
    Lfe,
}

impl Speaker {
    /// The bit hdmi-codec.c gives the speaker (`enum hdmi_codec_cea_spk_placement`).
    pub fn bit(self) -> u16 {
        1 << match self {
            Speaker::Fl => 0,
            Speaker::Fc => 1,
            Speaker::Fr => 2,
            Speaker::Flc => 3,
            Speaker::Frc => 4,
            Speaker::Rl => 5,
            Speaker::Rc => 6,
            Speaker::Rr => 7,
            Speaker::Rlc => 8,
            Speaker::Rrc => 9,
            Speaker::Lfe => 10,
        }
    }

    /// ALSA's channel position (`SND_CHMAP_*`, alsa/pcm.h; checked in tern-media's shim).
    pub fn alsa(self) -> u32 {
        match self {
            Speaker::Fl => 3,
            Speaker::Fr => 4,
            Speaker::Rl => 5,
            Speaker::Rr => 6,
            Speaker::Fc => 7,
            Speaker::Lfe => 8,
            Speaker::Rc => 11,
            Speaker::Flc => 12,
            Speaker::Frc => 13,
            Speaker::Rlc => 14,
            Speaker::Rrc => 15,
        }
    }

    /// The speaker of an ALSA channel position; `None` for N/A, unknown and positions HDMI's
    /// allocations don't use. ALSA's side left/right are taken as HDMI's rear left/right.
    pub fn from_alsa(pos: u32) -> Option<Speaker> {
        Some(match pos {
            3 => Speaker::Fl,
            4 => Speaker::Fr,
            5 | 9 => Speaker::Rl,
            6 | 10 => Speaker::Rr,
            7 => Speaker::Fc,
            8 => Speaker::Lfe,
            11 => Speaker::Rc,
            12 => Speaker::Flc,
            13 => Speaker::Frc,
            14 => Speaker::Rlc,
            15 => Speaker::Rrc,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Speaker::Fl => "FL",
            Speaker::Fc => "FC",
            Speaker::Fr => "FR",
            Speaker::Flc => "FLC",
            Speaker::Frc => "FRC",
            Speaker::Rl => "RL",
            Speaker::Rc => "RC",
            Speaker::Rr => "RR",
            Speaker::Rlc => "RLC",
            Speaker::Rrc => "RRC",
            Speaker::Lfe => "LFE",
        }
    }
}

const FL: u16 = 1;
const FC: u16 = 1 << 1;
const FR: u16 = 1 << 2;
const FLC: u16 = 1 << 3;
const FRC: u16 = 1 << 4;
const RL: u16 = 1 << 5;
const RC: u16 = 1 << 6;
const RR: u16 = 1 << 7;
const RLC: u16 = 1 << 8;
const RRC: u16 = 1 << 9;
const LFE: u16 = 1 << 10;

/// The speakers a sink's speaker-allocation byte gives (`hdmi_codec_spk_mask_from_alloc`).
pub fn speakers_from_alloc(alloc: u8) -> u16 {
    const BITS: [u16; 7] = [FL | FR, LFE, FC, RL | RR, RC, FLC | FRC, RLC | RRC];
    (0..7)
        .filter(|i| alloc & (1 << i) != 0)
        .fold(0, |m, i| m | BITS[i])
}

/// `hdmi_codec_channel_alloc`: (CA, channels, speakers), in the kernel's order of preference.
const CA_TABLE: [(u8, u8, u16); 43] = [
    (0x00, 2, FL | FR),
    (0x03, 4, FL | FR | LFE | FC),
    (0x02, 4, FL | FR | FC),
    (0x01, 4, FL | FR | LFE),
    (0x0b, 6, FL | FR | LFE | FC | RL | RR),
    (0x0a, 6, FL | FR | FC | RL | RR),
    (0x09, 6, FL | FR | LFE | RL | RR),
    (0x08, 6, FL | FR | RL | RR),
    (0x07, 6, FL | FR | LFE | FC | RC),
    (0x06, 6, FL | FR | FC | RC),
    (0x05, 6, FL | FR | LFE | RC),
    (0x04, 6, FL | FR | RC),
    (0x13, 8, FL | FR | LFE | FC | RL | RR | RLC | RRC),
    (0x1f, 8, FL | FR | LFE | FC | RL | RR | FLC | FRC),
    (0x12, 8, FL | FR | FC | RL | RR | RLC | RRC),
    (0x1e, 8, FL | FR | FC | RL | RR | FLC | FRC),
    (0x11, 8, FL | FR | LFE | RL | RR | RLC | RRC),
    (0x1d, 8, FL | FR | LFE | RL | RR | FLC | FRC),
    (0x10, 8, FL | FR | RL | RR | RLC | RRC),
    (0x1c, 8, FL | FR | RL | RR | FLC | FRC),
    (0x0f, 8, FL | FR | LFE | FC | RL | RR | RC),
    (0x1b, 8, FL | FR | LFE | RC | FC | FLC | FRC),
    (0x0e, 8, FL | FR | FC | RL | RR | RC),
    (0x1a, 8, FL | FR | RC | FC | FLC | FRC),
    (0x0d, 8, FL | FR | LFE | RL | RR | RC),
    (0x19, 8, FL | FR | LFE | RC | FLC | FRC),
    (0x0c, 8, FL | FR | RC | RL | RR),
    (0x18, 8, FL | FR | RC | FLC | FRC),
    (0x17, 8, FL | FR | LFE | FC | FLC | FRC),
    (0x16, 8, FL | FR | FC | FLC | FRC),
    (0x15, 8, FL | FR | LFE | FLC | FRC),
    (0x14, 8, FL | FR | FLC | FRC),
    (0x0b, 8, FL | FR | LFE | FC | RL | RR),
    (0x0a, 8, FL | FR | FC | RL | RR),
    (0x09, 8, FL | FR | LFE | RL | RR),
    (0x08, 8, FL | FR | RL | RR),
    (0x07, 8, FL | FR | LFE | FC | RC),
    (0x06, 8, FL | FR | FC | RC),
    (0x05, 8, FL | FR | LFE | RC),
    (0x04, 8, FL | FR | RC),
    (0x03, 8, FL | FR | LFE | FC),
    (0x02, 8, FL | FR | FC),
    (0x01, 8, FL | FR | LFE),
];

/// The CA the kernel picks for `channels` on a sink with speaker allocation `alloc`
/// (`hdmi_codec_get_ch_alloc_table_idx`); `None` when it refuses the open.
pub fn kernel_ca(channels: u8, alloc: u8) -> Option<u8> {
    if channels <= 2 || alloc & 0x7f == 0 {
        return Some(0);
    }
    let sink = speakers_from_alloc(alloc);
    CA_TABLE
        .iter()
        .find(|&&(_, n, mask)| n == channels && mask & sink == mask)
        .map(|&(ca, _, _)| ca)
}

/// The slots of a CA in the order `hdmi_codec_8ch_chmaps` gives them: channel i of the PCM
/// plays on the i-th (`None`: a slot the CA leaves silent).
pub fn ca_order(ca: u8) -> Vec<Option<Speaker>> {
    use Speaker::*;
    let rest: [Option<Speaker>; 6] = match ca {
        0x00 => [None; 6],
        0x01 => [Some(Lfe), None, None, None, None, None],
        0x02 => [None, Some(Fc), None, None, None, None],
        0x03 => [Some(Lfe), Some(Fc), None, None, None, None],
        0x04..=0x07 => {
            let lfe = (ca & 1 != 0).then_some(Lfe);
            let fc = (ca & 2 != 0).then_some(Fc);
            [lfe, fc, Some(Rc), None, None, None]
        }
        0x08..=0x0f => {
            let lfe = (ca & 1 != 0).then_some(Lfe);
            let fc = (ca & 2 != 0).then_some(Fc);
            let rc = (ca >= 0x0c).then_some(Rc);
            [lfe, fc, Some(Rl), Some(Rr), rc, None]
        }
        0x10..=0x13 => {
            let lfe = (ca & 1 != 0).then_some(Lfe);
            let fc = (ca & 2 != 0).then_some(Fc);
            [lfe, fc, Some(Rl), Some(Rr), Some(Rlc), Some(Rrc)]
        }
        _ => {
            let lfe = (ca & 1 != 0).then_some(Lfe);
            let fc = (ca & 2 != 0).then_some(Fc);
            // 0x14-0x1f as hdmi-codec.c's maps have them: its allocation masks also give
            // 0x18-0x1b RC and 0x1c-0x1f RL/RR, which the maps leave N/A (a kernel quirk);
            // the map is what ALSA reports, so nothing is written to those slots
            [lfe, fc, None, None, Some(Flc), Some(Frc)]
        }
    };
    let mut order = vec![Some(Fl), Some(Fr)];
    order.extend(rest);
    order
}

/// The order the kernel reports for a PCM of `channels` with CA `ca`.
pub fn kernel_order(ca: u8, channels: u8) -> Vec<Option<Speaker>> {
    let mut order = ca_order(ca);
    order.resize(usize::from(channels), None);
    order
}

/// The slots of an ALSA channel map read back after the open (`snd_pcm_get_chmap`).
pub fn order_from_alsa(positions: &[u32]) -> Vec<Option<Speaker>> {
    positions.iter().map(|&p| Speaker::from_alsa(p)).collect()
}

/// FFmpeg's channel ids (`enum AVChannel`) the plan reads.
pub mod chan {
    pub const FRONT_LEFT: i32 = 0;
    pub const FRONT_RIGHT: i32 = 1;
    pub const FRONT_CENTER: i32 = 2;
    pub const LOW_FREQUENCY: i32 = 3;
    pub const BACK_LEFT: i32 = 4;
    pub const BACK_RIGHT: i32 = 5;
    pub const FRONT_LEFT_OF_CENTER: i32 = 6;
    pub const FRONT_RIGHT_OF_CENTER: i32 = 7;
    pub const BACK_CENTER: i32 = 8;
    pub const SIDE_LEFT: i32 = 9;
    pub const SIDE_RIGHT: i32 = 10;
    pub const TOP_CENTER: i32 = 11;
    pub const TOP_FRONT_LEFT: i32 = 12;
    pub const TOP_FRONT_CENTER: i32 = 13;
    pub const TOP_FRONT_RIGHT: i32 = 14;
    pub const TOP_BACK_LEFT: i32 = 15;
    pub const TOP_BACK_CENTER: i32 = 16;
    pub const TOP_BACK_RIGHT: i32 = 17;
    pub const STEREO_LEFT: i32 = 29;
    pub const STEREO_RIGHT: i32 = 30;
    pub const WIDE_LEFT: i32 = 31;
    pub const WIDE_RIGHT: i32 = 32;
    pub const SURROUND_DIRECT_LEFT: i32 = 33;
    pub const SURROUND_DIRECT_RIGHT: i32 = 34;
    pub const LOW_FREQUENCY_2: i32 = 35;
    pub const TOP_SIDE_LEFT: i32 = 36;
    pub const TOP_SIDE_RIGHT: i32 = 37;
    pub const BOTTOM_FRONT_CENTER: i32 = 38;
    pub const BOTTOM_FRONT_LEFT: i32 = 39;
    pub const BOTTOM_FRONT_RIGHT: i32 = 40;
    pub const SIDE_SURROUND_LEFT: i32 = 41;
    pub const SIDE_SURROUND_RIGHT: i32 = 42;
    pub const TOP_SURROUND_LEFT: i32 = 43;
    pub const TOP_SURROUND_RIGHT: i32 = 44;
}

/// A stream's channels in FFmpeg's order: the set bits of its native layout `mask` when that
/// has `channels` of them, else FFmpeg's default layout for the count
/// (`av_channel_layout_default`: mono, stereo, 2.1, 4.0, 5.0(back), 5.1(back), 6.1, 7.1).
pub fn source_layout(mask: u64, channels: u8) -> Vec<i32> {
    use chan::*;
    if mask != 0 && mask.count_ones() == u32::from(channels) {
        return (0..64).filter(|b| mask & (1 << b) != 0).collect();
    }
    match channels {
        0 => Vec::new(),
        1 => vec![FRONT_CENTER],
        2 => vec![FRONT_LEFT, FRONT_RIGHT],
        3 => vec![FRONT_LEFT, FRONT_RIGHT, LOW_FREQUENCY],
        4 => vec![FRONT_LEFT, FRONT_RIGHT, FRONT_CENTER, BACK_CENTER],
        5 => vec![FRONT_LEFT, FRONT_RIGHT, FRONT_CENTER, BACK_LEFT, BACK_RIGHT],
        6 => vec![
            FRONT_LEFT,
            FRONT_RIGHT,
            FRONT_CENTER,
            LOW_FREQUENCY,
            BACK_LEFT,
            BACK_RIGHT,
        ],
        7 => vec![
            FRONT_LEFT,
            FRONT_RIGHT,
            FRONT_CENTER,
            LOW_FREQUENCY,
            BACK_CENTER,
            SIDE_LEFT,
            SIDE_RIGHT,
        ],
        _ => vec![
            FRONT_LEFT,
            FRONT_RIGHT,
            FRONT_CENTER,
            LOW_FREQUENCY,
            BACK_LEFT,
            BACK_RIGHT,
            SIDE_LEFT,
            SIDE_RIGHT,
        ],
    }
}

/// -3 dB.
const HALF_POWER: f64 = std::f64::consts::FRAC_1_SQRT_2;

/// Where a source channel plays when the sink has every speaker: its HDMI speaker and the gain
/// (below 1 for positions HDMI has no speaker for: heights and wides are folded onto the
/// nearest ear-level one). `None`: dropped (unknown positions). A layout with side channels
/// puts its back channels on the rear centre pair (7.1), one without them on the rear pair
/// (5.1(back)).
fn place(ch: i32, has_side: bool) -> Option<(Speaker, f64)> {
    use Speaker::*;
    use chan::*;
    Some(match ch {
        FRONT_LEFT | STEREO_LEFT => (Fl, 1.0),
        FRONT_RIGHT | STEREO_RIGHT => (Fr, 1.0),
        FRONT_CENTER => (Fc, 1.0),
        LOW_FREQUENCY | LOW_FREQUENCY_2 => (Lfe, 1.0),
        BACK_LEFT if has_side => (Rlc, 1.0),
        BACK_RIGHT if has_side => (Rrc, 1.0),
        BACK_LEFT => (Rl, 1.0),
        BACK_RIGHT => (Rr, 1.0),
        SIDE_LEFT => (Rl, 1.0),
        SIDE_RIGHT => (Rr, 1.0),
        FRONT_LEFT_OF_CENTER => (Flc, 1.0),
        FRONT_RIGHT_OF_CENTER => (Frc, 1.0),
        BACK_CENTER => (Rc, 1.0),
        WIDE_LEFT | TOP_FRONT_LEFT | BOTTOM_FRONT_LEFT => (Fl, HALF_POWER),
        WIDE_RIGHT | TOP_FRONT_RIGHT | BOTTOM_FRONT_RIGHT => (Fr, HALF_POWER),
        TOP_CENTER | TOP_FRONT_CENTER | BOTTOM_FRONT_CENTER => (Fc, HALF_POWER),
        SURROUND_DIRECT_LEFT | SIDE_SURROUND_LEFT | TOP_SIDE_LEFT | TOP_SURROUND_LEFT
        | TOP_BACK_LEFT => (Rl, HALF_POWER),
        SURROUND_DIRECT_RIGHT
        | SIDE_SURROUND_RIGHT
        | TOP_SIDE_RIGHT
        | TOP_SURROUND_RIGHT
        | TOP_BACK_RIGHT => (Rr, HALF_POWER),
        TOP_BACK_CENTER => (Rc, HALF_POWER),
        _ => return None,
    })
}

/// Where a speaker's signal goes when the PCM has no slot for it (the module comment's
/// levels); empty: dropped.
fn fold(s: Speaker) -> &'static [(Speaker, f64)] {
    use Speaker::*;
    match s {
        Fl | Fr => &[],
        Fc => &[(Fl, HALF_POWER), (Fr, HALF_POWER)],
        Lfe => &[],
        Rl => &[(Fl, HALF_POWER)],
        Rr => &[(Fr, HALF_POWER)],
        Rc => &[(Rl, HALF_POWER), (Rr, HALF_POWER)],
        Rlc => &[(Rl, HALF_POWER)],
        Rrc => &[(Rr, HALF_POWER)],
        Flc => &[(Fl, HALF_POWER)],
        Frc => &[(Fr, HALF_POWER)],
    }
}

/// Adds `gain` of `s` into `out` (gains per slot), folding it down while it has no slot.
fn route(s: Speaker, gain: f64, slots: &[Option<Speaker>], out: &mut [f64], depth: u8) {
    if let Some(i) = slots.iter().position(|&x| x == Some(s)) {
        out[i] += gain;
        return;
    }
    if depth > 4 {
        return;
    }
    for &(t, g) in fold(s) {
        route(t, gain * g, slots, out, depth + 1);
    }
}

/// The matrix from the source's channels to the PCM's slots.
#[derive(Clone, Debug, PartialEq)]
pub struct Matrix {
    /// Output slots (the PCM's channels).
    pub rows: usize,
    /// Source channels.
    pub cols: usize,
    /// Row-major: `gains[row * cols + col]`, as `swr_set_matrix` takes it with stride `cols`.
    pub gains: Vec<f64>,
    /// Some source channels were folded into others or dropped.
    pub downmix: bool,
    /// The factor every gain was scaled by so no output exceeds full scale (1 when none was
    /// needed).
    pub scale: f64,
}

impl Matrix {
    /// What the matrix does to `source`, for the journal.
    pub fn describe(&self, source: &[i32]) -> String {
        if self.is_reorder() {
            "channels moved, samples unchanged".into()
        } else if source == [chan::FRONT_CENTER] {
            "mono to both fronts at -3 dB".into()
        } else if self.downmix && self.scale < 1.0 {
            format!(
                "downmixed, scaled {:.1} dB so nothing clips",
                20.0 * self.scale.log10()
            )
        } else if self.downmix {
            "downmixed".into()
        } else {
            "mixed".into()
        }
    }

    pub fn gain(&self, row: usize, col: usize) -> f64 {
        self.gains[row * self.cols + col]
    }

    /// Whether this only moves channels (each output takes at most one input at unity, each
    /// input goes to exactly one output): the samples go out bit for bit.
    pub fn is_reorder(&self) -> bool {
        let unity = |g: f64| g == 0.0 || g == 1.0;
        self.gains.iter().all(|&g| unity(g))
            && (0..self.rows)
                .all(|r| (0..self.cols).filter(|&c| self.gain(r, c) != 0.0).count() <= 1)
            && (0..self.cols)
                .all(|c| (0..self.rows).filter(|&r| self.gain(r, c) != 0.0).count() == 1)
    }

    /// Applies the matrix to one frame of samples (tests and checks).
    pub fn apply(&self, input: &[f64]) -> Vec<f64> {
        (0..self.rows)
            .map(|r| (0..self.cols).map(|c| self.gain(r, c) * input[c]).sum())
            .collect()
    }
}

/// The matrix taking `source` (FFmpeg channel ids, in the decoder's order) to the PCM's
/// `slots` (in the order the kernel reports), with the module comment's levels.
pub fn matrix(source: &[i32], slots: &[Option<Speaker>]) -> Matrix {
    let rows = slots.len();
    let cols = source.len();
    let mut gains = vec![0.0; rows * cols];
    let mut downmix = false;
    let mono = source == [chan::FRONT_CENTER];
    let has_side = source.contains(&chan::SIDE_LEFT) || source.contains(&chan::SIDE_RIGHT);
    let mut col = vec![0.0; rows];
    for (c, &ch) in source.iter().enumerate() {
        col.iter_mut().for_each(|g| *g = 0.0);
        if mono {
            route(Speaker::Fl, HALF_POWER, slots, &mut col, 0);
            route(Speaker::Fr, HALF_POWER, slots, &mut col, 0);
        } else if let Some((s, g)) = place(ch, has_side) {
            if g < 1.0 || !slots.contains(&Some(s)) {
                downmix = true;
            }
            route(s, g, slots, &mut col, 0);
        } else {
            downmix = true;
        }
        for (r, g) in col.iter().enumerate() {
            gains[r * cols + c] = *g;
        }
    }
    let peak = (0..rows)
        .map(|r| (0..cols).map(|c| gains[r * cols + c].abs()).sum::<f64>())
        .fold(0.0, f64::max);
    let scale = if peak > 1.0 { 1.0 / peak } else { 1.0 };
    if scale < 1.0 {
        gains.iter_mut().for_each(|g| *g *= scale);
    }
    Matrix {
        rows,
        cols,
        gains,
        downmix,
        scale,
    }
}

/// A layout's usual name from its speakers: "2.0", "5.1", "7.1".
fn layout_name(speakers: impl Iterator<Item = Speaker>) -> String {
    layout_of(speakers).to_string()
}

/// The layout of these speakers.
fn layout_of(speakers: impl Iterator<Item = Speaker>) -> Layout {
    let (mut main, mut lfe) = (0u8, 0u8);
    for s in speakers {
        if s == Speaker::Lfe {
            lfe = lfe.saturating_add(1);
        } else {
            main = main.saturating_add(1);
        }
    }
    Layout { main, lfe }
}

/// The source's layout name ("5.1", "7.1"), counting its channels as placed on HDMI's.
pub fn source_name(source: &[i32]) -> String {
    source_layout_of(source).to_string()
}

/// The source's layout, counting its channels as placed on HDMI's.
pub fn source_layout_of(source: &[i32]) -> Layout {
    let has_side = source.contains(&chan::SIDE_LEFT) || source.contains(&chan::SIDE_RIGHT);
    let lfe = source
        .iter()
        .filter(|&&c| matches!(place(c, has_side), Some((Speaker::Lfe, _))))
        .count();
    let n = |c: usize| u8::try_from(c).unwrap_or(u8::MAX);
    Layout {
        main: n(source.len() - lfe),
        lfe: n(lfe),
    }
}

/// A channel layout by its speakers: 5.1 is five main channels and one LFE.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub main: u8,
    pub lfe: u8,
}

/// "5.1", for the log.
impl fmt::Display for Layout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.main, self.lfe)
    }
}

/// Channels folded together: from the stream's layout to the PCM's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Downmix {
    pub from: Layout,
    pub to: Layout,
}

/// "5.1 to 2.0", for the log.
impl fmt::Display for Downmix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} to {}", self.from, self.to)
    }
}

/// How a decoded stream goes out: the PCM's rate and channels, the channel allocation the
/// kernel will pick and its slot order, and what happens on the way.
#[derive(Clone, Debug, PartialEq)]
pub struct PcmPlan {
    /// The PCM's rate (the stream's, unless the sink doesn't list it: then resampled).
    pub rate: u32,
    /// The PCM's channels: 2, 4, 6 or 8.
    pub channels: u8,
    /// The CEA-861 channel allocation the kernel will choose.
    pub ca: u8,
    /// The PCM's slots in the order the kernel reports for that CA.
    pub order: Vec<Option<Speaker>>,
    /// The stream's channels as planned for (FFmpeg ids); the decoder's frames say again.
    pub source: Vec<i32>,
    pub stream_rate: u32,
    /// "5.1 to 2.0" when channels are folded together, else empty.
    pub downmix: String,
    /// The same, typed.
    pub mix: Option<Downmix>,
    /// Why these channels and this rate, for the log.
    pub why: String,
}

impl PcmPlan {
    pub fn resampled(&self) -> bool {
        self.rate != self.stream_rate
    }

    /// The channel-status bytes AES0-AES3: consumer, linear PCM (not non-audio), not
    /// copyrighted; original, PCM coder; source and channel unspecified; the rate code.
    pub fn channel_status(&self) -> [u8; 4] {
        [
            iec61937::AES0_CON_NOT_COPYRIGHT,
            iec61937::AES1_CON_ORIGINAL | iec61937::AES1_CON_PCM_CODER,
            0x00,
            iec61937::fs_code(self.rate).unwrap_or(0x01),
        ]
    }

    /// alsa-lib's `hdmi:` device with these channel-status bytes (the iec958 plugin, as for
    /// passthrough, here with linear PCM).
    pub fn alsa_device(&self, base: &str) -> String {
        let s = self.channel_status();
        format!(
            "{base},AES0=0x{:02x},AES1=0x{:02x},AES2=0x{:02x},AES3=0x{:02x}",
            s[0], s[1], s[2], s[3]
        )
    }

    /// The order as names, "FL FR LFE FC RL RR" ("-" for a silent slot).
    pub fn order_names(order: &[Option<Speaker>]) -> String {
        order
            .iter()
            .map(|s| s.map_or("-", Speaker::name))
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn matrix(&self) -> Matrix {
        matrix(&self.source, &self.order)
    }
}

impl fmt::Display for PcmPlan {
    /// `LPCM 48000 Hz x 6 ch, CA 0x0b (FL FR LFE FC RL RR)` and the downmix.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "LPCM {} Hz x {} ch, CA 0x{:02x} ({})",
            self.rate,
            self.channels,
            self.ca,
            Self::order_names(&self.order)
        )?;
        if !self.downmix.is_empty() {
            write!(f, ", downmix {}", self.downmix)?;
        }
        if self.resampled() {
            write!(f, ", resampled from {} Hz", self.stream_rate)?;
        }
        Ok(())
    }
}

/// The options FFmpeg's decoder for `codec` (its FFmpeg name) opens with. Only the AC-3
/// decoders (`ac3`, `eac3`, float and fixed) compress the dynamic range by default
/// (`drc_scale` 1.0, ac3dec_float.c); without `drc` they get 0, the track as mastered. The
/// others apply none to turn off: DTS skips its core's DRC byte (dca_core.c), TrueHD, AAC
/// (it parses DRC, never applies it) and Opus have no such option.
pub fn decoder_options(codec: &str, drc: bool) -> Vec<(&'static str, &'static str)> {
    match codec {
        "ac3" | "eac3" | "ac3_fixed" if !drc => vec![("drc_scale", "0")],
        _ => Vec::new(),
    }
}

/// The order to write samples in, once the PCM is open: the channel map ALSA reads back
/// (`read_back`, `SND_CHMAP_*` positions) when it covers the PCM's channels and has the
/// front pair, else the plan's model of the kernel. The text says which, for the log.
pub fn routing(plan: &PcmPlan, read_back: Option<&[u32]>) -> (Vec<Option<Speaker>>, String) {
    let planned = PcmPlan::order_names(&plan.order);
    let Some(map) = read_back else {
        return (
            plan.order.clone(),
            format!("no channel map read back: the planned {planned}"),
        );
    };
    let mut order = order_from_alsa(map);
    order.truncate(usize::from(plan.channels));
    let fronts = order.contains(&Some(Speaker::Fl)) && order.contains(&Some(Speaker::Fr));
    if order.len() < usize::from(plan.channels) || !fronts {
        return (
            plan.order.clone(),
            format!("the channel map read back ({map:?}) is unusable: the planned {planned}"),
        );
    }
    let got = PcmPlan::order_names(&order);
    if order == plan.order {
        (order, format!("channel map {got}, as planned"))
    } else {
        (
            order,
            format!("channel map {got} read back, not the planned {planned}: following ALSA's"),
        )
    }
}

/// The most channels a decoded stream may have: the binding describes a frame's first 16,
/// and the matrix has a column for each.
pub const MAX_SOURCE_CHANNELS: usize = 16;

/// What a resampler is built for: a decoded frame's channel count and layout (FFmpeg ids,
/// the first 16), sample format (`AVSampleFormat`) and rate. A frame of another kind needs
/// another resampler: the binding refuses to convert it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameKind {
    pub channels: i32,
    pub layout: Vec<i32>,
    pub format: i32,
    pub rate: i32,
}

impl FrameKind {
    /// Why no resampler can take frames of this kind; `None` when one can be tried.
    pub fn refusal(&self) -> Option<String> {
        if self.channels <= 0 || self.layout.is_empty() {
            Some("a frame with no channels".into())
        } else if self.channels as usize > MAX_SOURCE_CHANNELS {
            Some(format!(
                "{} channels, more than {MAX_SOURCE_CHANNELS}",
                self.channels
            ))
        } else if self.layout.len() != self.channels as usize {
            Some(format!(
                "{} channels with {} positions",
                self.channels,
                self.layout.len()
            ))
        } else if self.rate <= 0 || self.format < 0 {
            Some("a frame with no sample rate or format".into())
        } else {
            None
        }
    }

    /// Why a resampler built for `self` can't take a frame of kind `frame`; `None` when it
    /// is the same kind.
    pub fn mismatch(&self, frame: &FrameKind) -> Option<String> {
        (self != frame).then(|| format!("a frame of {frame} for a resampler of {self}"))
    }
}

impl fmt::Display for FrameKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ch ({}), format {}, {} Hz",
            self.channels,
            source_name(&self.layout),
            self.format,
            self.rate
        )
    }
}

/// The longest priming a decoder's first frame may be late by and still get silence.
pub const MAX_PRIMING_US: i64 = 1_000_000;

/// The frames of silence before a decoder's first frame: a decoder that trims its priming
/// (AAC, Opus) or waits for a sync (TrueHD) starts later than the first packet the player
/// timed the audio from, and silence for the difference keeps the clock on the stream's
/// time. None for a frame on time or early, or later than [`MAX_PRIMING_US`].
pub fn priming_frames(first_packet_us: i64, first_frame_us: i64, rate: u32) -> u64 {
    let shift = first_frame_us.saturating_sub(first_packet_us);
    if shift <= 0 || shift > MAX_PRIMING_US {
        return 0;
    }
    (shift as u64) * u64::from(rate) / 1_000_000
}

/// The priming state of a decoder since its last reset: the time of the first packet that
/// decoded without an error (the one the player times the audio from), and whether a frame
/// has come.
#[derive(Clone, Debug, Default)]
pub struct Priming {
    first_packet_us: Option<i64>,
    /// No packet since the reset decoded without an error.
    unconfirmed: bool,
    started: bool,
}

impl Priming {
    /// Before a packet goes to the decoder, with its time.
    pub fn packet(&mut self, ts_us: Option<i64>) {
        if self.first_packet_us.is_none() && !self.started {
            self.first_packet_us = ts_us;
            self.unconfirmed = true;
        }
    }

    /// After the packet: on an error before any packet decoded, the player doesn't time the
    /// audio from it (it drops the packet and what it gave), so neither does this.
    pub fn packet_done(&mut self, ok: bool) {
        if !self.unconfirmed {
            return;
        }
        if ok {
            self.unconfirmed = false;
        } else {
            *self = Priming::default();
        }
    }

    /// At each decoded frame: the frames of silence to put before it (only the first since
    /// the reset can have any).
    pub fn frame(&mut self, frame_us: Option<i64>, rate: u32) -> u64 {
        if self.started {
            return 0;
        }
        self.started = true;
        match (self.first_packet_us, frame_us) {
            (Some(p), Some(f)) => priming_frames(p, f, rate),
            _ => 0,
        }
    }

    pub fn reset(&mut self) {
        *self = Priming::default();
    }
}

/// The plan to try when the PCM refuses `plan`: stereo, which every sink takes, unless the
/// refused one was already stereo.
pub fn retry_plan(plan: &PcmPlan) -> Option<PcmPlan> {
    (plan.channels > 2).then(|| plan.stereo_fallback())
}

impl PcmPlan {
    /// Stereo at a rate any sink takes, for when the planned open is refused.
    pub fn stereo_fallback(&self) -> PcmPlan {
        let rate = if self.rate <= 48000 {
            self.rate
        } else if self.rate.is_multiple_of(44100) {
            44100
        } else {
            48000
        };
        let order = kernel_order(0, 2);
        let m = matrix(&self.source, &order);
        PcmPlan {
            rate,
            channels: 2,
            ca: 0,
            downmix: if m.downmix && self.source != [chan::FRONT_CENTER] {
                format!("{} to 2.0", source_name(&self.source))
            } else {
                String::new()
            },
            mix: (m.downmix && self.source != [chan::FRONT_CENTER]).then(|| Downmix {
                from: source_layout_of(&self.source),
                to: Layout { main: 2, lfe: 0 },
            }),
            order,
            source: self.source.clone(),
            stream_rate: self.stream_rate,
            why: "stereo after the planned open was refused".into(),
        }
    }
}

/// The rate for `channels` of a `source_rate` stream: its own when allowed; else the highest
/// allowed of its family (44.1 or 48 kHz) not above it, then the lowest above it; else 48,
/// then 44.1 kHz; else any allowed.
fn pick_rate(source_rate: u32, allowed: impl Fn(u32) -> bool) -> Option<u32> {
    if allowed(source_rate) {
        return Some(source_rate);
    }
    let family_44 = source_rate.is_multiple_of(11025);
    let family: Vec<u32> = PI5_RATES
        .iter()
        .copied()
        .filter(|r| r.is_multiple_of(11025) == family_44 && *r != 32000)
        .collect();
    family
        .iter()
        .rev()
        .find(|&&r| r <= source_rate && allowed(r))
        .or_else(|| family.iter().find(|&&r| r > source_rate && allowed(r)))
        .copied()
        .or_else(|| [48000, 44100].into_iter().find(|&r| allowed(r)))
        .or_else(|| PI5_RATES.iter().rev().copied().find(|&r| allowed(r)))
}

/// Plans the PCM for a decoded stream of `source` channels (FFmpeg ids, [`source_layout`])
/// at `source_rate` on the sink `eld` describes. With no ELD (the TV in standby, or no sink),
/// what the kernel opens then: stereo at up to 48 kHz. Of the even channel counts the kernel
/// can lay out on the sink's speakers at a rate it lists, the one that gives the most source
/// channels a speaker of their own wins, the smallest among equals; mono and stereo stay 2.
pub fn plan(source: &[i32], source_rate: u32, eld: Option<&Eld>) -> PcmPlan {
    let alloc = eld.map_or(0, |e| e.speakers & 0x7f);
    let allows = |rate: u32, n: u8| match eld {
        Some(e) => e.kernel_allows(rate, n) && e.lists_pcm(rate, n),
        None => n <= 2 && PI5_RATES[..3].contains(&rate),
    };
    let has_side = source.contains(&chan::SIDE_LEFT) || source.contains(&chan::SIDE_RIGHT);
    let mono = source == [chan::FRONT_CENTER];
    let max_n: u8 = if source.len() <= 2 { 2 } else { 8 };
    let mut best: Option<(usize, u8, u32, u8)> = None;
    for n in [2u8, 4, 6, 8].into_iter().filter(|&n| n <= max_n) {
        let Some(ca) = kernel_ca(n, alloc) else {
            continue;
        };
        let Some(rate) = pick_rate(source_rate, |r| allows(r, n)) else {
            continue;
        };
        let order = kernel_order(ca, n);
        let own = if mono {
            0
        } else {
            source
                .iter()
                .filter(|&&c| {
                    place(c, has_side).is_some_and(|(s, g)| g == 1.0 && order.contains(&Some(s)))
                })
                .count()
        };
        if best.is_none_or(|(b, ..)| own > b) {
            best = Some((own, n, rate, ca));
        }
    }
    // stereo at 48 kHz is the last resort (no allowed rate at all: an ELD that lists
    // nothing the kernel opens; the open will say)
    let (_, channels, rate, ca) = best.unwrap_or((0, 2, 48000, 0));
    let order = kernel_order(ca, channels);
    let m = matrix(source, &order);
    let mix = (m.downmix && !mono).then(|| Downmix {
        from: source_layout_of(source),
        to: layout_of(order.iter().flatten().copied()),
    });
    let downmix = if m.downmix && !mono {
        format!(
            "{} to {}",
            source_name(source),
            layout_name(order.iter().flatten().copied())
        )
    } else {
        String::new()
    };
    let sink = match eld {
        None => "no ELD (the TV in standby or no sink): stereo, as the kernel then opens".into(),
        Some(e) if alloc == 0 => format!("{:?} gives no speakers: stereo", e.monitor_name),
        Some(e) => format!(
            "{:?} has {}",
            e.monitor_name,
            PcmPlan::order_names(
                &[
                    Speaker::Fl,
                    Speaker::Fr,
                    Speaker::Lfe,
                    Speaker::Fc,
                    Speaker::Rl,
                    Speaker::Rr,
                    Speaker::Rc,
                    Speaker::Flc,
                    Speaker::Frc,
                    Speaker::Rlc,
                    Speaker::Rrc,
                ]
                .into_iter()
                .filter(|s| speakers_from_alloc(alloc) & s.bit() != 0)
                .map(Some)
                .collect::<Vec<_>>()
            )
        ),
    };
    PcmPlan {
        rate,
        channels,
        ca,
        order,
        source: source.to_vec(),
        stream_rate: source_rate,
        downmix,
        mix,
        why: sink,
    }
}

#[cfg(test)]
mod tests;
