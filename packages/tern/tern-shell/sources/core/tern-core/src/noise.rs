// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Low-level noise, the idle fill a kept-alive decoded (LPCM) output may carry instead of
//! digital zeros: some sound systems take a long run of zeros for the end of the sound and
//! mute or sleep, and take their time to come back; noise far below hearing keeps them on.
//! Only ever in place of silence the sink makes up (idle fill, a lead-in, a gap's fill, the
//! decoder's priming), never added to the stream's audio and never on a compressed
//! (IEC 61937) wire, whose idle fill is [`crate::iec61937::IdleFill`].
//!
//! The level: an RMS of 10^(-100/20) = 1e-5 of full scale, -100 dBFS, and never a sample
//! above -89 dBFS. It is written in the sample format the PCM was opened with
//! ([`NoiseFormat`]), which is in each format
//! - S32_LE (decoded audio on the Pi: `alsa::Format::S32`): 21,475 LSB RMS, peaks at most
//!   74,390 LSB (-89.2 dBFS); HDMI carries the top 24 bits, where it is 84 LSB RMS: never
//!   all zeros;
//! - S16_LE (not opened for decoded audio now): 0.33 LSB RMS, rounded to the nearest LSB,
//!   so about one sample in eight is +1 or -1 and the rest 0 (peaks 1 LSB, -90.3 dBFS): the
//!   LSB still toggles.
//!
//! Any other format has no exact scaling here and gets no noise ([`NoiseFormat::of`] is
//! `None`; the sink then idles on zeros and says so): noise for one width written into
//! another would be loud (S32 samples read as S16 are near full-scale hiss).
//!
//! The distribution is Gaussian-like: the sum of four uniform 16-bit values (Irwin-Hall,
//! n = 4) scaled to unit variance, so it stops at 3.46 sigma (the -89 dBFS peaks). Four values
//! come from one draw of SplitMix64 (Steele, Lea and Flood's generator, written here from its
//! published definition), seeded, so a sink's noise is the same from run to run and tests
//! compare it byte for byte; only IEEE arithmetic that rounds the same everywhere (sums,
//! products, a square root, `round`) goes into a sample. Samples are drawn one after the
//! other across the channels of each frame, so the channels are uncorrelated.

/// What a kept-alive decoded (LPCM) output carries while the stream has nothing to play (a
/// pause, a seek), and in the silence the sink makes up meanwhile (`Settings::audio_idle_pcm`,
/// `TERN_AUDIO_IDLE_PCM`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PcmIdle {
    /// Digital silence.
    Zeros,
    /// Noise at [`NOISE_DBFS`] ([`IdleNoise`]).
    Noise,
}

impl PcmIdle {
    pub fn name(self) -> &'static str {
        match self {
            PcmIdle::Zeros => "zeros",
            PcmIdle::Noise => "low-level noise",
        }
    }
}

/// The noise's RMS level, in dB of full scale.
pub const NOISE_DBFS: f64 = -100.0;

/// [`NOISE_DBFS`] as a fraction of full scale: the noise's standard deviation.
pub const NOISE_SIGMA: f64 = 1e-5;

/// The highest peak the noise reaches, in dB of full scale (S32: -89.2; S16: one LSB,
/// -90.3).
pub const NOISE_PEAK_DBFS: f64 = -89.0;

/// The seed a sink's noise starts from.
pub const NOISE_SEED: u64 = 0x7465_726e_6e6f_6973;

/// The sample formats the noise has an exact level for: signed little-endian integers that
/// fill their bytes. A sink names the format its PCM opened with ([`NoiseFormat::of`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoiseFormat {
    /// S16_LE.
    S16,
    /// S32_LE (decoded audio on the Pi).
    S32,
}

impl NoiseFormat {
    /// The format of a PCM sample of `bytes` bytes with `bits` significant bits (signed,
    /// little-endian); `None` for any the noise has no exact scaling for (24 bits in 4 bytes
    /// or in 3, 8 bits, float): zeros there.
    pub fn of(bytes: usize, bits: u32) -> Option<NoiseFormat> {
        match (bytes, bits) {
            (2, 16) => Some(NoiseFormat::S16),
            (4, 32) => Some(NoiseFormat::S32),
            _ => None,
        }
    }

    pub fn bytes(self) -> usize {
        match self {
            NoiseFormat::S16 => 2,
            NoiseFormat::S32 => 4,
        }
    }

    pub fn bits(self) -> u32 {
        match self {
            NoiseFormat::S16 => 16,
            NoiseFormat::S32 => 32,
        }
    }

    /// The noise's standard deviation in LSBs: [`NOISE_SIGMA`] of 2^(bits - 1).
    pub fn sigma_lsb(self) -> f64 {
        NOISE_SIGMA * 2f64.powi(self.bits() as i32 - 1)
    }

    /// The largest sample the noise can be, in LSBs: its bound (four lanes at their
    /// extreme, 3.46 sigma) rounded as a sample is.
    pub fn peak_lsb(self) -> i32 {
        (LANES_MID / lanes_sigma() * self.sigma_lsb()).round() as i32
    }
}

/// The middle of the sum of four 16-bit lanes, and how far it reaches either way.
const LANES_MID: f64 = 4.0 * 65535.0 / 2.0;

/// The standard deviation of the sum of four uniform 16-bit lanes (each (65536^2 - 1) / 12).
fn lanes_sigma() -> f64 {
    (4.0 * (65536.0f64 * 65536.0 - 1.0) / 12.0).sqrt()
}

/// A seeded source of noise samples ([`PcmIdle::Noise`]) in one sample format.
#[derive(Clone, Debug)]
pub struct IdleNoise {
    state: u64,
    format: NoiseFormat,
}

impl IdleNoise {
    pub fn new(seed: u64, format: NoiseFormat) -> Self {
        IdleNoise {
            state: seed,
            format,
        }
    }

    pub fn format(&self) -> NoiseFormat {
        self.format
    }

    /// SplitMix64's next value.
    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// One value of mean 0 and variance 1: the sum of the four 16-bit parts of one draw,
    /// centred and scaled (each part's variance is (65536^2 - 1) / 12).
    pub fn unit(&mut self) -> f64 {
        let v = self.next_u64();
        let sum: u64 = (0..4).map(|i| (v >> (16 * i)) & 0xffff).sum();
        (sum as f64 - LANES_MID) / lanes_sigma()
    }

    /// One sample, in LSBs of the format, rounded to the nearest.
    pub fn sample(&mut self) -> i32 {
        (self.unit() * self.format.sigma_lsb()).round() as i32
    }

    /// Fills `out` with noise samples in the format, interleaved as the PCM takes them: one
    /// draw per sample (a part-sample left at the end stays zeros).
    pub fn fill(&mut self, out: &mut [u8]) {
        match self.format {
            NoiseFormat::S16 => {
                for s in out.as_chunks_mut::<2>().0 {
                    *s = (self.sample() as i16).to_le_bytes();
                }
            }
            NoiseFormat::S32 => {
                for s in out.as_chunks_mut::<4>().0 {
                    *s = self.sample().to_le_bytes();
                }
            }
        }
    }

    /// Appends `bytes` of noise to `out`.
    pub fn extend(&mut self, out: &mut Vec<u8>, bytes: usize) {
        let start = out.len();
        out.resize(start + bytes, 0);
        self.fill(&mut out[start..]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats(xs: &[f64]) -> (f64, f64) {
        let n = xs.len() as f64;
        let mean = xs.iter().sum::<f64>() / n;
        let var = xs.iter().map(|x| (x - mean) * (x - mean)).sum::<f64>() / n;
        (mean, var.sqrt())
    }

    #[test]
    fn the_noise_is_seeded_and_the_same_every_time() {
        let mut a = IdleNoise::new(NOISE_SEED, NoiseFormat::S32);
        let first: Vec<i32> = (0..8).map(|_| a.sample()).collect();
        assert_eq!(first, FIRST_S32);
        let mut b = IdleNoise::new(NOISE_SEED, NoiseFormat::S32);
        let mut bytes = vec![0u8; 32];
        b.fill(&mut bytes);
        let again: Vec<i32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| i32::from_le_bytes(*c))
            .collect();
        assert_eq!(again, FIRST_S32);
        // another seed, other noise
        let mut c = IdleNoise::new(NOISE_SEED + 1, NoiseFormat::S32);
        assert_ne!((0..8).map(|_| c.sample()).collect::<Vec<_>>(), FIRST_S32);
    }

    /// The first eight S32 samples from [`NOISE_SEED`].
    const FIRST_S32: [i32; 8] = [5303, -17400, 13977, 14861, 12336, 22980, 7776, -4654];

    #[test]
    fn the_noise_is_at_minus_100_dbfs_and_gaussian_like() {
        let mut g = IdleNoise::new(NOISE_SEED, NoiseFormat::S32);
        let xs: Vec<f64> = (0..400_000).map(|_| g.unit()).collect();
        let (mean, sd) = stats(&xs);
        assert!(mean.abs() < 0.01, "{mean}");
        assert!((sd - 1.0).abs() < 0.01, "{sd}");
        // Irwin-Hall n = 4: bounded at 2 sqrt(3) sigma, and about 68 % within one sigma
        assert!(xs.iter().all(|x| x.abs() <= 2.0 * 3f64.sqrt() + 1e-9));
        let within = xs.iter().filter(|x| x.abs() <= 1.0).count() as f64 / xs.len() as f64;
        assert!((within - 0.67).abs() < 0.02, "{within}");
        // in S32: 1e-5 of 2^31, -100 dBFS
        let s32: Vec<f64> = (0..400_000).map(|_| f64::from(g.sample())).collect();
        let (_, sd) = stats(&s32);
        let dbfs = 20.0 * (sd / 2f64.powi(31)).log10();
        assert!((dbfs - NOISE_DBFS).abs() < 0.1, "{dbfs} dBFS");
        let sigma = NoiseFormat::S32.sigma_lsb();
        assert!((sigma - 21_474.836_48).abs() < 1e-6);
        // the 24 bits HDMI carries: about 84 LSB
        assert!((sigma / 256.0 - 83.886).abs() < 0.01);
    }

    #[test]
    fn in_s16_the_noise_toggles_the_lsb_now_and_then() {
        let mut g = IdleNoise::new(NOISE_SEED, NoiseFormat::S16);
        let s: Vec<i32> = (0..400_000).map(|_| g.sample()).collect();
        assert!(s.iter().all(|v| (-1..=1).contains(v)), "under one LSB RMS");
        let toggled = s.iter().filter(|&&v| v != 0).count() as f64 / s.len() as f64;
        // P(|x| >= 0.5 / 0.328) for Irwin-Hall n = 4: about one in eight
        assert!((0.10..0.15).contains(&toggled), "{toggled}");
        let ups = s.iter().filter(|&&v| v == 1).count();
        let downs = s.iter().filter(|&&v| v == -1).count();
        assert!(ups.abs_diff(downs) < s.len() / 100, "{ups} {downs}");
    }

    #[test]
    fn the_channels_are_uncorrelated() {
        // 8 channels interleaved: each pair's correlation near zero
        let mut g = IdleNoise::new(NOISE_SEED, NoiseFormat::S32);
        let frames = 50_000;
        let xs: Vec<f64> = (0..frames * 8).map(|_| g.unit()).collect();
        for a in 0..8 {
            for b in a + 1..8 {
                let c = (0..frames)
                    .map(|f| xs[f * 8 + a] * xs[f * 8 + b])
                    .sum::<f64>()
                    / frames as f64;
                assert!(c.abs() < 0.02, "channels {a} and {b}: {c}");
            }
        }
        // nor is a channel with its next sample
        let c = (0..frames - 1)
            .map(|f| xs[f * 8] * xs[(f + 1) * 8])
            .sum::<f64>()
            / frames as f64;
        assert!(c.abs() < 0.02, "{c}");
    }

    /// In each format a PCM may open with, written as the sink writes it: no sample above
    /// the stated peak (S32: 74,390 LSB, -89.2 dBFS; S16: 1 LSB, -90.3 dBFS), both within
    /// [`NOISE_PEAK_DBFS`], and the RMS at -100 dBFS where the format resolves it.
    #[test]
    fn in_each_format_no_sample_is_above_the_stated_peak() {
        for (f, peak) in [(NoiseFormat::S16, 1), (NoiseFormat::S32, 74_390)] {
            assert_eq!(f.peak_lsb(), peak, "{f:?}");
            let full = 2f64.powi(f.bits() as i32 - 1);
            let peak_dbfs = 20.0 * (f64::from(peak) / full).log10();
            assert!(peak_dbfs <= NOISE_PEAK_DBFS, "{f:?}: {peak_dbfs} dBFS");
            let mut g = IdleNoise::new(NOISE_SEED, f);
            let mut out = Vec::new();
            g.extend(&mut out, 1_000_000 * f.bytes());
            let xs: Vec<i32> = match f {
                NoiseFormat::S16 => out
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| i32::from(i16::from_le_bytes(*b)))
                    .collect(),
                NoiseFormat::S32 => out
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| i32::from_le_bytes(*b))
                    .collect(),
            };
            assert_eq!(
                xs.len(),
                1_000_000,
                "{f:?}: one sample per {} bytes",
                f.bytes()
            );
            let top = xs.iter().map(|x| x.unsigned_abs()).max().unwrap_or(0);
            assert!(top <= peak as u32, "{f:?}: {top} LSB");
            assert!(top > 0, "{f:?}: not all zeros");
            if f == NoiseFormat::S32 {
                let rms = (xs.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>() / xs.len() as f64)
                    .sqrt();
                let dbfs = 20.0 * (rms / full).log10();
                assert!((dbfs - NOISE_DBFS).abs() < 0.1, "{dbfs} dBFS");
            }
        }
    }

    /// Only formats with an exact scaling get noise: 24 bits in 4 bytes (S24_LE) would come
    /// out at -52 dBFS with S32's scaling, S32 samples written into S16 near full scale.
    #[test]
    fn a_format_without_an_exact_scaling_gets_none() {
        assert_eq!(NoiseFormat::of(2, 16), Some(NoiseFormat::S16));
        assert_eq!(NoiseFormat::of(4, 32), Some(NoiseFormat::S32));
        for (bytes, bits) in [(4, 24), (3, 24), (1, 8), (4, 16), (2, 32), (8, 64), (0, 0)] {
            assert_eq!(
                NoiseFormat::of(bytes, bits),
                None,
                "{bytes} bytes, {bits} bits"
            );
        }
        // a buffer not of whole samples: the part-sample stays zeros
        let mut g = IdleNoise::new(NOISE_SEED, NoiseFormat::S32);
        let mut v = vec![7u8];
        g.extend(&mut v, 6);
        assert_eq!(v.len(), 7);
        assert_eq!((v[0], &v[5..]), (7, &[0u8, 0][..]));
    }
}
