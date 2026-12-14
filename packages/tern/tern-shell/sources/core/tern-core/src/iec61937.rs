// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Bitstream passthrough over HDMI (IEC 61937 in IEC 60958 frames): what rate and channel
//! count carry each codec, the channel-status bytes, checks on the bursts FFmpeg's `spdif`
//! muxer writes, and the sink's ELD (which formats it takes).
//!
//! Values: FFmpeg `libavformat/spdif.h` and `spdifenc.c` (burst types, repetition periods);
//! `alsa/asoundef.h` and the kernel's `include/sound/asoundef.h` (channel-status codes);
//! `drivers/gpu/drm/vc4/vc4_hdmi.c` (the Pi 5 takes 32-192 kHz, up to 8 channels, and switches
//! to HBR for a non-audio stream on 8 channels).

use std::fmt;

/// Pa and Pb, the burst preamble's sync words.
pub const SYNC_PA: u16 = 0xF872;
pub const SYNC_PB: u16 = 0x4E1F;
pub const BURST_HEADER_BYTES: usize = 8;

/// The codecs Tern can pass through.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Codec {
    Ac3,
    Eac3,
    TrueHd,
    /// DTS core (types I-III): not in milestone 0, accepted where it costs nothing.
    Dts,
    /// DTS-HD (type IV); `hd_ma` when the stream is Master Audio (8 channels, HBR).
    DtsHd {
        hd_ma: bool,
    },
}

impl Codec {
    pub fn name(&self) -> &'static str {
        match self {
            Codec::Ac3 => "AC3",
            Codec::Eac3 => "E-AC3",
            Codec::TrueHd => "TrueHD",
            Codec::Dts => "DTS",
            Codec::DtsHd { hd_ma: true } => "DTS-HD MA",
            Codec::DtsHd { hd_ma: false } => "DTS-HD HRA",
        }
    }

    /// The CTA-861 audio format code the sink lists for this codec in its ELD/EDID.
    pub fn sad_format_code(&self) -> u8 {
        match self {
            Codec::Ac3 => 2,
            Codec::Dts => 7,
            Codec::Eac3 => 10,
            Codec::DtsHd { .. } => 11,
            Codec::TrueHd => 12,
        }
    }

    /// The burst data type (Pc bits 0-6) the muxer writes for this codec.
    pub fn burst_types(&self) -> &'static [u8] {
        match self {
            Codec::Ac3 => &[0x01],
            Codec::Eac3 => &[0x15],
            Codec::TrueHd => &[0x16],
            Codec::Dts => &[0x0b, 0x0c, 0x0d],
            Codec::DtsHd { .. } => &[0x11, 0x0b, 0x0c, 0x0d],
        }
    }
}

impl fmt::Display for Codec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// How a codec travels over HDMI: the ALSA stream that carries it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WireFormat {
    pub codec: Codec,
    /// The ALSA rate (the IEC 60958 frame rate per channel pair).
    pub rate: u32,
    /// 2, or 8 for high bitrate (HBR) audio.
    pub channels: u8,
    /// Channel status byte 3: the sampling frequency code of the link.
    pub aes3: u8,
    /// The muxer's `dtshd_rate` option, for DTS-HD; 0 otherwise.
    pub dtshd_rate: u32,
}

impl WireFormat {
    pub fn hbr(&self) -> bool {
        self.channels == 8
    }

    /// Bytes of one interleaved S16 frame on the wire.
    pub fn frame_bytes(&self) -> usize {
        usize::from(self.channels) * 2
    }

    /// The channel-status bytes AES0-AES3: consumer, non-audio, not copyrighted; original,
    /// PCM coder category; source and channel unspecified; the link's rate code.
    pub fn channel_status(&self) -> [u8; 4] {
        [
            AES0_NONAUDIO | AES0_CON_NOT_COPYRIGHT,
            AES1_CON_ORIGINAL | AES1_CON_PCM_CODER,
            0x00,
            self.aes3,
        ]
    }

    /// The bytes one burst of this codec takes on the wire (the muxer's `pkt_offset`), where
    /// it is fixed; `None` for DTS, whose period follows the stream.
    pub fn burst_bytes(&self) -> Option<usize> {
        match self.codec {
            Codec::Ac3 => Some(6144),
            Codec::Eac3 => Some(24576),
            Codec::TrueHd => Some(61440),
            Codec::Dts | Codec::DtsHd { .. } => None,
        }
    }

    /// alsa-lib's `hdmi:` device for the card with these channel-status bytes. On the Pi 5
    /// that device is alsa-lib's iec958 plugin (`cards/vc4-hdmi.conf`): it turns the S16 words
    /// into IEC958 subframes, the only format the hardware takes, sets the channel status in
    /// them and writes it to the card's "IEC958 Playback Default" control.
    pub fn alsa_device(&self, base: &str) -> String {
        let s = self.channel_status();
        format!(
            "{base},AES0=0x{:02x},AES1=0x{:02x},AES2=0x{:02x},AES3=0x{:02x}",
            s[0], s[1], s[2], s[3]
        )
    }
}

impl fmt::Display for WireFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} as IEC 61937 at {} Hz x {} ch{} (AES3 0x{:02x})",
            self.codec,
            self.rate,
            self.channels,
            if self.hbr() { " HBR" } else { "" },
            self.aes3
        )
    }
}

pub const AES0_NONAUDIO: u8 = 1 << 1;
pub const AES0_CON_NOT_COPYRIGHT: u8 = 1 << 2;
pub const AES1_CON_ORIGINAL: u8 = 1 << 7;
pub const AES1_CON_PCM_CODER: u8 = 0x02;

/// The IEC 60958-3 sampling-frequency code for a link rate (alsa-lib and kernel
/// `asoundef.h`); `None` for a rate without one.
pub fn fs_code(rate: u32) -> Option<u8> {
    Some(match rate {
        22050 => 0x04,
        24000 => 0x06,
        32000 => 0x03,
        44100 => 0x00,
        48000 => 0x02,
        88200 => 0x08,
        96000 => 0x0a,
        128000 => 0x8b,
        176400 => 0x0c,
        192000 => 0x0e,
        705600 => 0x8d,
        768000 => 0x09,
        _ => return None,
    })
}

/// The rates the Pi 5's HDMI audio takes (`vc4_hdmi_audio_cpu_dai_drv`).
pub const PI5_RATES: [u32; 7] = [32000, 44100, 48000, 88200, 96000, 176400, 192000];

/// The rate of a DTS stream's core: the 48 kHz family's cores run at 48 kHz (a 96 kHz
/// stream is a 48 kHz core with an X96 or XLL extension), the 44.1 kHz family's at 44.1 kHz;
/// 32 kHz and lower stay as they are.
pub fn dts_core_rate(stream_rate: u32) -> u32 {
    if stream_rate > 48000 && stream_rate.is_multiple_of(48000) {
        48000
    } else if stream_rate > 44100 && stream_rate.is_multiple_of(44100) {
        44100
    } else {
        stream_rate
    }
}

/// How `codec` at `stream_rate` goes over HDMI, or `None` when the Pi can't carry it:
/// - AC3 at the stream's rate, DTS at its core's ([`dts_core_rate`]), 2 channels;
/// - E-AC3 at four times the stream's rate, 2 channels (192 kHz for 48 kHz);
/// - TrueHD (MAT) at four times 48 or 44.1 kHz on 8 channels (HBR), with the link's rate
///   (768 or 705.6 kHz) in the channel status;
/// - DTS-HD only with a 48 kHz core: Master Audio at 192 kHz on 8 channels (HBR, a 768 kHz
///   link, `dtshd_rate` 768000), High Resolution at 192 kHz on 2 (`dtshd_rate` 192000).
///   The `spdif` muxer's repetition period is `dtshd_rate` × 512 / the core's rate and must
///   be a power of two (spdifenc.c `spdif_header_dts4`): a 44.1 kHz core at those rates gives
///   8916 or 2229 and the muxer refuses every packet, a 32 kHz core 12288 or 3072. Those
///   streams go as their DTS core, or decoded (`audio::choose_audio`): the 44.1 kHz family's
///   link (705.6 kHz) would fit the arithmetic, but no receiver has been seen to lock to it.
pub fn wire_format(codec: Codec, stream_rate: u32) -> Option<WireFormat> {
    let family_48 = stream_rate.is_multiple_of(48000) || stream_rate == 32000;
    let (rate, channels, link) = match codec {
        Codec::Ac3 => (stream_rate, 2, stream_rate),
        Codec::Dts => {
            let core = dts_core_rate(stream_rate);
            (core, 2, core)
        }
        Codec::Eac3 => (stream_rate.checked_mul(4)?, 2, stream_rate.checked_mul(4)?),
        Codec::TrueHd => {
            if family_48 {
                (192000, 8, 768000)
            } else {
                (176400, 8, 705600)
            }
        }
        Codec::DtsHd { .. } if dts_core_rate(stream_rate) != 48000 => return None,
        Codec::DtsHd { hd_ma: true } => (192000, 8, 768000),
        Codec::DtsHd { hd_ma: false } => (192000, 2, 192000),
    };
    if !PI5_RATES.contains(&rate) {
        return None;
    }
    let dtshd_rate = match codec {
        Codec::DtsHd { hd_ma: true } => 768000,
        Codec::DtsHd { hd_ma: false } => 192000,
        _ => 0,
    };
    Some(WireFormat {
        codec,
        rate,
        channels,
        aes3: fs_code(link)?,
        dtshd_rate,
    })
}

/// The repetition period, in IEC 60958 frames, that the `spdif` muxer computes for a DTS-HD
/// burst (spdifenc.c: `dtshd_rate` × samples per frame / the core's rate), and whether it is
/// one the muxer takes (512 to 16384, a power of two). For tests and the log.
pub fn dtshd_period(dtshd_rate: u32, core_rate: u32, samples: u32) -> (u64, bool) {
    let period = u64::from(dtshd_rate) * u64::from(samples) / u64::from(core_rate.max(1));
    (
        period,
        period.is_power_of_two() && (512..=16384).contains(&period),
    )
}

/// IEC 61937-1's pause data-burst (Pc data type 3): it tells the decoder that the stream
/// goes on after a gap and to stay muted meanwhile.
pub const PAUSE_TYPE: u8 = 0x03;

/// What the PCM carries while a stream that goes on has nothing to play (a pause, a seek):
/// IEC 61937 pause bursts, or zeros (IEC 60958 frames with the non-audio channel status the
/// `hdmi:` device keeps, and no burst), or, for TrueHD only, empty MAT frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleFill {
    PauseBursts,
    Zeros,
    /// TrueHD: whole IEC 61937 bursts of the MAT data type back to back at the stream's
    /// cadence, each a MAT frame with its codes and nothing but padding where the access
    /// units would be ([`empty_mat_burst`]): the link carries "TrueHD" throughout and the
    /// receiver's decoder starves. On any other wire it means [`IdleFill::PauseBursts`].
    EmptyMat,
}

impl IdleFill {
    pub fn name(self) -> &'static str {
        match self {
            IdleFill::PauseBursts => "pause bursts",
            IdleFill::Zeros => "zeros",
            IdleFill::EmptyMat => "empty MAT frames",
        }
    }

    /// What this fill is on `wire`: [`IdleFill::EmptyMat`] only on TrueHD.
    pub fn on(self, wire: &WireFormat) -> IdleFill {
        match self {
            IdleFill::EmptyMat if wire.codec != Codec::TrueHd => IdleFill::PauseBursts,
            f => f,
        }
    }
}

/// The MAT frame inside a TrueHD burst, as FFmpeg's `spdif` muxer lays it out
/// (`libavformat/spdifenc.c`, `spdif_header_truehd`, FFmpeg 9.0.3): 61,424 bytes (the
/// burst's Pd, in bytes for TrueHD), the burst 61,440 with its 8-byte preamble and 8 bytes of
/// zeros after the frame (the muxer's `pkt_offset`). Three codes sit at fixed places in the
/// frame: a 20-byte start code at 0, a 12-byte middle code at 30,708 and a 16-byte end code
/// in the last 16 bytes; TrueHD access units fill the rest in order, split around the codes,
/// with zeros as padding where the stream's timing leaves room. An empty frame is the codes
/// and zeros. The muxer swaps each pair of bytes into the little-endian 16-bit words the PCM
/// takes, as for any burst's payload.
pub const MAT_FRAME_BYTES: usize = 61_424;
/// The MAT start code and where it sits in the frame.
pub const MAT_START_CODE: (usize, [u8; 20]) = (
    0,
    [
        0x07, 0x9e, 0x00, 0x03, 0x84, 0x01, 0x01, 0x01, 0x80, 0x00, 0x56, 0xa5, 0x3b, 0xf4, 0x81,
        0x83, 0x49, 0x80, 0x77, 0xe0,
    ],
);
/// The MAT middle code and where it sits.
pub const MAT_MIDDLE_CODE: (usize, [u8; 12]) = (
    30_708,
    [
        0xc3, 0xc1, 0x42, 0x49, 0x3b, 0xfa, 0x82, 0x83, 0x49, 0x80, 0x77, 0xe0,
    ],
);
/// The MAT end code and where it sits: the frame's last 16 bytes.
pub const MAT_END_CODE: (usize, [u8; 16]) = (
    MAT_FRAME_BYTES - 16,
    [
        0xc3, 0xc2, 0xc0, 0xc4, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x97,
        0x11,
    ],
);

// `empty_mat_burst` swaps the codes' bytes alone: each starts on a word of the frame
const _: () = assert!(
    MAT_START_CODE.0.is_multiple_of(2)
        && MAT_MIDDLE_CODE.0.is_multiple_of(2)
        && MAT_END_CODE.0.is_multiple_of(2)
        && MAT_START_CODE.1.len().is_multiple_of(2)
        && MAT_MIDDLE_CODE.1.len().is_multiple_of(2)
        && MAT_END_CODE.1.len().is_multiple_of(2)
);

/// Appends one IEC 61937 TrueHD burst carrying an empty MAT frame ([`MAT_FRAME_BYTES`]):
/// Pa, Pb, Pc = 0x16 (TrueHD), Pd = 61,424, the frame's bytes swapped in pairs, 8 zero bytes:
/// 61,440 bytes, 3,840 frames of 8 x S16 (60 runs of [`WireFormat::rewind_align`]'s 64).
/// Whether a receiver takes a MAT frame without an access unit for a valid one is not known
/// (FFmpeg's muxer makes frames that are mostly padding when the stream's timing leaves gaps,
/// but never one with none); its TrueHD decoder has nothing to decode either way.
pub fn empty_mat_burst(out: &mut Vec<u8>) {
    let start = out.len();
    out.resize(start + 61_440, 0);
    let b = &mut out[start..];
    let pc = u16::from(Codec::TrueHd.burst_types()[0]);
    for (i, w) in [SYNC_PA, SYNC_PB, pc, MAT_FRAME_BYTES as u16]
        .iter()
        .enumerate()
    {
        b[2 * i..2 * i + 2].copy_from_slice(&w.to_le_bytes());
    }
    let frame = &mut b[BURST_HEADER_BYTES..BURST_HEADER_BYTES + MAT_FRAME_BYTES];
    let codes: [(usize, &[u8]); 3] = [
        (MAT_START_CODE.0, &MAT_START_CODE.1),
        (MAT_MIDDLE_CODE.0, &MAT_MIDDLE_CODE.1),
        (MAT_END_CODE.0, &MAT_END_CODE.1),
    ];
    // the muxer's byte swap (each pair of the frame becomes a little-endian word) on the
    // codes alone: they start at even offsets and have even lengths, and the zeros between
    // them stay zeros swapped, so the burst is the same at a fraction of the work (a
    // lead-in is several bursts, built while the PCM runs on what is queued)
    for (at, code) in codes {
        let dst = frame[at..at + code.len()].as_chunks_mut::<2>().0;
        for (d, w) in dst.iter_mut().zip(code.as_chunks::<2>().0) {
            *d = [w[1], w[0]];
        }
    }
}

impl WireFormat {
    /// The pause burst's repetition period in this wire's PCM frames. From the standard (IEC
    /// 61937-1 defines the pause data-burst; the periods are in its parts for each format):
    /// 3 IEC 60958 frames for AC3 and DTS, as the kernel's uniphier driver has them too
    /// (`sound/soc/uniphier/aio.h`, "Repetition period of Pause data-burst"), and 4 for
    /// E-AC3 (through secondary summaries of IEC 61937-3: the standard's tables weren't
    /// available). From practice, as nothing here gives MAT's: on HBR (TrueHD, DTS-HD MA)
    /// four 8-channel frames, 16 IEC 60958 frames of the link, the period a long-used player
    /// sends TrueHD's pause bursts at. DTS-HD's 4 is a guess with no source (the kernel has
    /// 3 for DTS types I to III): to settle on a sound system that takes DTS-HD. A burst
    /// starts each period (see [`idle_fill`]); 4 divides [`WireFormat::rewind_align`]'s 64.
    pub fn pause_period(&self) -> usize {
        match self.codec {
            Codec::Ac3 | Codec::Dts => 3,
            Codec::Eac3 | Codec::TrueHd | Codec::DtsHd { .. } => 4,
        }
    }

    /// A pause burst's gap-length word: the gap one period stands for, in sample periods of
    /// the paused stream (48 kHz, or 44.1 kHz for TrueHD's other family), the unit the
    /// long-used player counts the gap in for TrueHD (its rate times the pause's length).
    /// AC3 and DTS run the wire at the stream's rate, so a period of 3 frames is a gap of 3;
    /// E-AC3, DTS-HD and TrueHD run it at four times the rate (on HBR each 8-channel frame at
    /// 192 kHz carries four IEC 60958 frames), so a period of 4 frames is a gap of 1. Each
    /// burst gives its own period, so the gaps add up to the pause as it goes on; that player
    /// gives the whole gap in the first burst of a run instead, which an open-ended pause
    /// can't know.
    pub fn pause_gap(&self) -> u16 {
        let frames_per_sample = match self.codec {
            Codec::Ac3 | Codec::Dts => 1,
            Codec::Eac3 | Codec::TrueHd | Codec::DtsHd { .. } => 4,
        };
        (self.pause_period() / frames_per_sample).max(1) as u16
    }

    /// Frames a rewind of this wire's PCM takes back a multiple of, and what writes, idle
    /// fill and silence come in, so the PCM's write position stays on such a boundary: 64 on
    /// HBR, else 1. On HBR alsa-lib's iec958 plugin (the Pi's `hdmi:` device, 8 channels of
    /// non-audio data as one stream) moves its channel-status position on by four IEC 60958
    /// frames for each PCM frame it converts, but a rewind of n frames moves it back by only
    /// n (modulo the 192-frame block): each rewind would shift the block's start by 3n frames.
    /// 3n is a whole number of blocks when n is a multiple of 64. MAT and DTS-HD MA bursts
    /// are multiples of 64 frames, so cutting at their starts keeps to it.
    pub fn rewind_align(&self) -> u64 {
        if self.hbr() { 64 } else { 1 }
    }

    /// Frames between the places idle fill may be cut: whole pause periods, in multiples of
    /// [`WireFormat::rewind_align`].
    pub fn idle_step(&self) -> usize {
        let (p, a) = (self.pause_period(), self.rewind_align() as usize);
        if a % p == 0 { a } else { p * a }
    }

    /// Frames between the places `fill`'s idle may be cut on this wire: a whole burst for
    /// [`IdleFill::EmptyMat`] on TrueHD (3,840: a switch between the stream's MAT frames and
    /// empty ones falls on a frame's boundary, never inside one), else
    /// [`WireFormat::idle_step`].
    pub fn idle_unit(&self, fill: IdleFill) -> usize {
        match (fill.on(self), self.burst_bytes()) {
            (IdleFill::EmptyMat, Some(b)) => b / self.frame_bytes(),
            _ => self.idle_step(),
        }
    }
}

/// Appends idle for `wire` to `out` as the PCM's S16_LE words: `frames` rounded down to
/// [`WireFormat::idle_unit`] (whole pause periods, or whole empty MAT bursts; the count
/// returned). A pause burst, as IEC 61937-1 defines the pause data-burst: Pa, Pb, Pc = 3
/// (pause), Pd = 32 (the payload in bits: two words), the gap-length word
/// ([`WireFormat::pause_gap`]) and a reserved zero word; then zeros to the end of the period
/// ([`WireFormat::pause_period`]). An empty MAT burst: [`empty_mat_burst`].
pub fn idle_fill(wire: &WireFormat, fill: IdleFill, frames: usize, out: &mut Vec<u8>) -> usize {
    let fill = fill.on(wire);
    let step = wire.idle_unit(fill);
    let frames = frames / step * step;
    if fill == IdleFill::EmptyMat {
        for _ in 0..frames / step {
            empty_mat_burst(out);
        }
        return frames;
    }
    let period = wire.pause_period();
    let bytes = frames * wire.frame_bytes();
    let start = out.len();
    out.resize(start + bytes, 0);
    if fill == IdleFill::Zeros {
        return frames;
    }
    let burst_bytes = period * wire.frame_bytes();
    let gap = wire.pause_gap();
    for b in out[start..].chunks_exact_mut(burst_bytes) {
        for (i, w) in [SYNC_PA, SYNC_PB, u16::from(PAUSE_TYPE), 32, gap]
            .iter()
            .enumerate()
        {
            b[2 * i..2 * i + 2].copy_from_slice(&w.to_le_bytes());
        }
    }
    frames
}

/// One burst's preamble.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BurstHeader {
    /// Pc bits 0-6.
    pub data_type: u8,
    /// Pc bits 8-12 (the AC3 bitstream mode, the DTS-HD subtype).
    pub type_info: u8,
    /// Pd: payload length, in bits or bytes depending on the type.
    pub length_code: u16,
}

impl BurstHeader {
    /// The payload in bytes: E-AC3, TrueHD and DTS-HD give Pd in bytes, the others in bits.
    pub fn payload_bytes(&self) -> usize {
        match self.data_type {
            0x15 | 0x16 | 0x11 => usize::from(self.length_code),
            _ => usize::from(self.length_code).div_ceil(8),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BurstError {
    Short(usize),
    NoSync,
    UnexpectedType { got: u8, codec: Codec },
    WrongSize { got: usize, want: usize },
    PayloadTooLong { payload: usize, burst: usize },
}

impl fmt::Display for BurstError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BurstError::Short(n) => write!(f, "burst of {n} bytes is shorter than its header"),
            BurstError::NoSync => f.write_str("burst doesn't start with Pa/Pb"),
            BurstError::UnexpectedType { got, codec } => {
                write!(f, "burst type 0x{got:02x} is not {codec}")
            }
            BurstError::WrongSize { got, want } => {
                write!(f, "burst of {got} bytes, expected {want}")
            }
            BurstError::PayloadTooLong { payload, burst } => {
                write!(f, "payload of {payload} bytes in a burst of {burst}")
            }
        }
    }
}

/// Reads the preamble of a burst in the muxer's output: 16-bit little-endian words, the way
/// S16_LE samples carry them.
pub fn parse_burst_header(bytes: &[u8]) -> Result<BurstHeader, BurstError> {
    if bytes.len() < BURST_HEADER_BYTES {
        return Err(BurstError::Short(bytes.len()));
    }
    let word = |i: usize| u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]]);
    if word(0) != SYNC_PA || word(1) != SYNC_PB {
        return Err(BurstError::NoSync);
    }
    let pc = word(2);
    Ok(BurstHeader {
        data_type: (pc & 0x7f) as u8,
        type_info: ((pc >> 8) & 0x1f) as u8,
        length_code: word(3),
    })
}

/// Checks one burst as the muxer wrote it for `wire`: preamble, type, total size (the
/// repetition period, zero padded), and that the payload fits.
pub fn check_burst(wire: &WireFormat, bytes: &[u8]) -> Result<BurstHeader, BurstError> {
    let h = parse_burst_header(bytes)?;
    if !wire.codec.burst_types().contains(&h.data_type) {
        return Err(BurstError::UnexpectedType {
            got: h.data_type,
            codec: wire.codec,
        });
    }
    if let Some(want) = wire.burst_bytes()
        && bytes.len() != want
    {
        return Err(BurstError::WrongSize {
            got: bytes.len(),
            want,
        });
    }
    if h.payload_bytes() + BURST_HEADER_BYTES > bytes.len() {
        return Err(BurstError::PayloadTooLong {
            payload: h.payload_bytes(),
            burst: bytes.len(),
        });
    }
    Ok(h)
}

/// A CTA-861 short audio descriptor, from the EDID or the ELD.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sad {
    pub format_code: u8,
    pub max_channels: u8,
    /// Bit 0 32 kHz, 1 44.1, 2 48, 3 88.2, 4 96, 5 176.4, 6 192.
    pub rates: u8,
    /// The format-dependent third byte (for AC3 the max bitrate / 8 kHz; for E-AC3 and MAT,
    /// bit 0 flags Dolby Atmos/JOC support).
    pub byte3: u8,
}

impl Sad {
    pub fn from_bytes(b: [u8; 3]) -> Self {
        Self {
            format_code: (b[0] >> 3) & 0x0f,
            max_channels: (b[0] & 0x07) + 1,
            rates: b[1] & 0x7f,
            byte3: b[2],
        }
    }

    pub fn format_name(&self) -> &'static str {
        match self.format_code {
            1 => "LPCM",
            2 => "AC3",
            3 => "MPEG-1",
            4 => "MP3",
            5 => "MPEG-2",
            6 => "AAC",
            7 => "DTS",
            8 => "ATRAC",
            9 => "DSD",
            10 => "E-AC3",
            11 => "DTS-HD",
            12 => "MAT (TrueHD)",
            13 => "DST",
            14 => "WMA Pro",
            15 => "extended",
            _ => "reserved",
        }
    }

    pub fn rates_khz(&self) -> Vec<&'static str> {
        const NAMES: [&str; 7] = ["32", "44.1", "48", "88.2", "96", "176.4", "192"];
        (0..7)
            .filter(|b| self.rates & (1 << b) != 0)
            .map(|b| NAMES[b])
            .collect()
    }
}

impl fmt::Display for Sad {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {}ch {} kHz (byte3 0x{:02x})",
            self.format_name(),
            self.max_channels,
            self.rates_khz().join("/"),
            self.byte3
        )
    }
}

/// The HDMI sink's ELD as ALSA's "ELD" control gives it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Eld {
    pub version: u8,
    pub monitor_name: String,
    pub sads: Vec<Sad>,
    /// The speaker-allocation byte (ELD byte 7, CTA-861 bits: 0 FL/FR, 1 LFE, 2 FC, 3 RL/RR,
    /// 4 RC, 5 FLC/FRC, 6 RLC/RRC): what LPCM channels the kernel can lay out
    /// (`crate::pcm`).
    pub speakers: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EldError {
    Empty,
    TooShort(usize),
    BadVersion(u8),
}

impl fmt::Display for EldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EldError::Empty => f.write_str("ELD is empty (no sink, or hot-plug low)"),
            EldError::TooShort(n) => write!(f, "ELD of {n} bytes is cut short"),
            EldError::BadVersion(v) => write!(f, "ELD version {v} is unknown"),
        }
    }
}

impl Eld {
    /// Parses the ELD: version in byte 0 bits 3-7 (2, or 31 for a vendor ELD), the monitor
    /// name length in byte 4, the SAD count in byte 5, the name from byte 20, then the SADs.
    pub fn parse(data: &[u8]) -> Result<Eld, EldError> {
        if data.is_empty() || data.iter().all(|&b| b == 0) {
            return Err(EldError::Empty);
        }
        if data.len() < 20 {
            return Err(EldError::TooShort(data.len()));
        }
        let version = data[0] >> 3;
        if version != 2 && version != 31 {
            return Err(EldError::BadVersion(version));
        }
        let mnl = usize::from(data[4] & 0x1f);
        let sad_count = usize::from(data[5] >> 4);
        let name_end = 20 + mnl;
        let sads_end = name_end + 3 * sad_count;
        if data.len() < sads_end {
            return Err(EldError::TooShort(data.len()));
        }
        let monitor_name = data[20..name_end]
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| {
                if c.is_ascii_graphic() || c == b' ' {
                    char::from(c)
                } else {
                    '?'
                }
            })
            .collect();
        let sads = data[name_end..sads_end]
            .as_chunks::<3>()
            .0
            .iter()
            .map(|s| Sad::from_bytes(*s))
            .collect();
        Ok(Eld {
            version,
            monitor_name,
            sads,
            speakers: data[7] & 0x7f,
        })
    }

    /// Whether the sink lists `codec` at the wire format's needs: its SAD present, and for
    /// HBR formats room for 8 channels.
    pub fn supports(&self, wire: &WireFormat) -> bool {
        let code = wire.codec.sad_format_code();
        self.sads
            .iter()
            .any(|s| s.format_code == code && (!wire.hbr() || s.max_channels >= 8 || code == 12))
    }

    /// Whether the kernel's HDMI audio driver will open the PCM at the wire format's rate
    /// and channels for this ELD. On the Pi 5, hdmi-codec limits the PCM by the ELD at open
    /// (`hdmi_codec_startup` → `snd_pcm_hw_constraint_eld`, sound/core/pcm_drm_eld.c): a
    /// rate is allowed when a SAD with at least that many channels lists it (32, 44.1 and
    /// 48 kHz always), and the channels up to the most any SAD listing the rate has (2
    /// always). Compressed formats count at the rates they go out at: AC-3 and DTS at their
    /// own (2 channels), E-AC-3 at the 176.4/192 kHz family (2 channels), DTS-HD and MAT at
    /// it with 8. A wire format it fails is refused by `snd_pcm_hw_params` (the stream
    /// would play silent), so the choice passes it over.
    pub fn kernel_takes(&self, wire: &WireFormat) -> bool {
        self.kernel_allows(wire.rate, wire.channels)
    }

    /// The same rule for an ALSA stream of `rate` × `channels`, whatever it carries.
    pub fn kernel_allows(&self, rate: u32, channels: u8) -> bool {
        let Some(bit) = PI5_RATES.iter().position(|&r| r == rate) else {
            return false;
        };
        let channels = u32::from(channels);
        let mut rates: u8 = 0b111;
        for sad in &self.sads {
            if channels <= kernel_max_channels(sad) {
                rates |= kernel_rate_mask(sad);
            }
        }
        let most = self
            .sads
            .iter()
            .filter(|s| kernel_rate_mask(s) & (1 << bit) != 0)
            .map(kernel_max_channels)
            .max()
            .unwrap_or(0)
            .max(2);
        rates & (1 << bit) != 0 && channels <= most
    }

    /// Whether the sink lists LPCM at `rate` with at least `channels` (its LPCM short audio
    /// descriptors; with none, the basic audio every HDMI sink takes: 2 channels at 32,
    /// 44.1 and 48 kHz).
    pub fn lists_pcm(&self, rate: u32, channels: u8) -> bool {
        let Some(bit) = PI5_RATES.iter().position(|&r| r == rate) else {
            return false;
        };
        let mut lpcm = self.sads.iter().filter(|s| s.format_code == 1).peekable();
        if lpcm.peek().is_none() {
            return channels <= 2 && bit <= 2;
        }
        lpcm.any(|s| s.max_channels >= channels && s.rates & (1 << bit) != 0)
    }

    /// Whether the sink says it takes Dolby Atmos in E-AC3 (JOC) or MAT.
    pub fn atmos(&self) -> bool {
        self.sads
            .iter()
            .any(|s| (s.format_code == 10 || s.format_code == 12) && s.byte3 & 0x01 != 0)
    }
}

/// The rates a SAD allows the PCM, as the kernel reads it (pcm_drm_eld.c, `sad_rate_mask`):
/// bits as [`Sad::rates`].
fn kernel_rate_mask(sad: &Sad) -> u8 {
    const R32: u8 = 1;
    const R44: u8 = 1 << 1;
    const R48: u8 = 1 << 2;
    const R176: u8 = 1 << 5;
    const R192: u8 = 1 << 6;
    // the 44.1 kHz family (44.1, 88.2, 176.4) and the 48 kHz family (48, 96, 192)
    let families = |m32: u8, m44: u8, m48: u8| {
        let mut m = 0;
        if sad.rates & R32 != 0 {
            m |= m32;
        }
        if sad.rates & (R44 | 1 << 3 | R176) != 0 {
            m |= m44;
        }
        if sad.rates & (R48 | 1 << 4 | R192) != 0 {
            m |= m48;
        }
        m
    };
    match sad.format_code {
        2 | 7 => families(R32, R44, R48),
        10..=12 => families(0, R176, R192),
        _ => sad.rates & 0x7f,
    }
}

/// The channels a SAD allows the PCM, as the kernel reads it (`sad_max_channels`).
fn kernel_max_channels(sad: &Sad) -> u32 {
    match sad.format_code {
        2 | 7 | 10 => 2,
        11 | 12 => 8,
        _ => u32::from(sad.max_channels),
    }
}

/// The order in which the formats of a file's audio streams are preferred: the richest the
/// sink takes first.
pub fn preference(codec: Codec) -> u8 {
    match codec {
        Codec::TrueHd => 5,
        Codec::DtsHd { hd_ma: true } => 4,
        Codec::Eac3 => 3,
        Codec::DtsHd { hd_ma: false } => 2,
        Codec::Ac3 => 1,
        Codec::Dts => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_is_pause_bursts_at_the_codecs_period_or_zeros() {
        let words = |b: &[u8]| -> Vec<u16> {
            b.as_chunks::<2>()
                .0
                .iter()
                .map(|w| u16::from_le_bytes(*w))
                .collect()
        };
        // AC3: 3 frames of 2 words, the burst fills its period
        let ac3 = wire_format(Codec::Ac3, 48000).unwrap();
        let mut out = Vec::new();
        assert_eq!(idle_fill(&ac3, IdleFill::PauseBursts, 7, &mut out), 6);
        assert_eq!(
            words(&out),
            [0xf872, 0x4e1f, 3, 32, 3, 0, 0xf872, 0x4e1f, 3, 32, 3, 0]
        );
        let h = parse_burst_header(&out).unwrap();
        assert_eq!((h.data_type, h.payload_bytes()), (PAUSE_TYPE, 4));
        // E-AC3 at 192 kHz: 4 frames, two words of padding; the gap one 48 kHz period
        let eac3 = wire_format(Codec::Eac3, 48000).unwrap();
        out.clear();
        assert_eq!(idle_fill(&eac3, IdleFill::PauseBursts, 4, &mut out), 4);
        assert_eq!(words(&out), [0xf872, 0x4e1f, 3, 32, 1, 0, 0, 0]);
        // TrueHD on HBR: a burst every four 8-channel frames (16 IEC 60958 frames), the gap
        // one 48 kHz period, in runs of 64 frames (the rewind rule)
        let thd = wire_format(Codec::TrueHd, 48000).unwrap();
        assert_eq!(
            (thd.pause_period(), thd.pause_gap(), thd.idle_step()),
            (4, 1, 64)
        );
        out.clear();
        assert_eq!(idle_fill(&thd, IdleFill::PauseBursts, 130, &mut out), 128);
        assert_eq!(out.len(), 128 * 16);
        let burst = [0xf872, 0x4e1f, 3, 32, 1, 0, 0, 0];
        for b in out.as_chunks::<64>().0 {
            assert_eq!(words(&b[..16]), burst);
            assert!(b[16..].iter().all(|&x| x == 0));
        }
        // the period and the gap per format: the gap one period stands for in the stream's
        // sample periods
        for (codec, period_gap) in [
            (Codec::Ac3, (3, 3)),
            (Codec::Dts, (3, 3)),
            (Codec::Eac3, (4, 1)),
            (Codec::TrueHd, (4, 1)),
            (Codec::DtsHd { hd_ma: true }, (4, 1)),
            (Codec::DtsHd { hd_ma: false }, (4, 1)),
        ] {
            let w = wire_format(codec, 48000).unwrap();
            assert_eq!((w.pause_period(), w.pause_gap()), period_gap, "{codec:?}");
        }
        out.clear();
        assert_eq!(idle_fill(&thd, IdleFill::Zeros, 63, &mut out), 0);
        assert_eq!(idle_fill(&thd, IdleFill::Zeros, 70, &mut out), 64);
        assert!(out.iter().all(|&b| b == 0) && out.len() == 64 * 16);
    }

    /// An empty MAT burst as FFmpeg's `spdif` muxer lays out a TrueHD burst
    /// (`libavformat/spdifenc.c`): the preamble with Pc 0x16 and Pd 61,424, a MAT frame
    /// whose start, middle and end codes sit where the muxer puts them and whose bytes are
    /// swapped in pairs, zeros everywhere else, 8 zero bytes to the burst's 61,440.
    #[test]
    fn an_empty_mat_burst_is_the_muxers_layout_with_nothing_in_it() {
        let thd = wire_format(Codec::TrueHd, 48000).unwrap();
        let mut b = Vec::new();
        empty_mat_burst(&mut b);
        assert_eq!(b.len(), 61_440);
        assert_eq!(b.len() / thd.frame_bytes(), 3840);
        let h = check_burst(&thd, &b).unwrap();
        assert_eq!((h.data_type, h.payload_bytes()), (0x16, MAT_FRAME_BYTES));
        assert_eq!(
            &b[..8],
            &[0x72, 0xf8, 0x1f, 0x4e, 0x16, 0x00, 0xf0, 0xef],
            "Pa Pb Pc Pd as little-endian words"
        );
        // the frame as the muxer had it before its swap
        let frame: Vec<u8> = b[8..8 + MAT_FRAME_BYTES]
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|w| [w[1], w[0]])
            .collect();
        assert_eq!(&frame[..20], &MAT_START_CODE.1);
        assert_eq!(&frame[..4], &[0x07, 0x9e, 0x00, 0x03]);
        assert_eq!(&frame[30_708..30_720], &MAT_MIDDLE_CODE.1);
        assert_eq!(&frame[61_408..], &MAT_END_CODE.1);
        assert_eq!(&frame[61_408..61_412], &[0xc3, 0xc2, 0xc0, 0xc4]);
        let codes = [0..20, 30_708..30_720, 61_408..61_424];
        for (i, x) in frame.iter().enumerate() {
            if !codes.iter().any(|r| r.contains(&i)) {
                assert_eq!(*x, 0, "padding at byte {i} of the frame");
            }
        }
        assert!(b[8 + MAT_FRAME_BYTES..].iter().all(|&x| x == 0));
        assert_eq!(b.len() - 8 - MAT_FRAME_BYTES, 8);
    }

    /// Empty MAT frames as idle fill: whole bursts on TrueHD (a boundary every 3,840 frames,
    /// 60 runs of 64), pause bursts on any other wire.
    #[test]
    fn empty_mat_idle_is_whole_bursts_on_truehd_only() {
        let thd = wire_format(Codec::TrueHd, 48000).unwrap();
        assert_eq!(thd.idle_unit(IdleFill::EmptyMat), 3840);
        assert_eq!(thd.idle_unit(IdleFill::PauseBursts), 64);
        assert_eq!(thd.idle_unit(IdleFill::Zeros), 64);
        assert_eq!(3840 % thd.rewind_align(), 0);
        let mut out = Vec::new();
        assert_eq!(idle_fill(&thd, IdleFill::EmptyMat, 3839, &mut out), 0);
        assert!(out.is_empty());
        assert_eq!(
            idle_fill(&thd, IdleFill::EmptyMat, 3 * 3840 + 100, &mut out),
            3 * 3840
        );
        let mut one = Vec::new();
        empty_mat_burst(&mut one);
        assert_eq!(out.len(), 3 * one.len());
        for b in out.chunks_exact(one.len()) {
            assert_eq!(b, &one[..]);
        }
        for codec in [Codec::Ac3, Codec::Eac3] {
            let w = wire_format(codec, 48000).unwrap();
            assert_eq!(IdleFill::EmptyMat.on(&w), IdleFill::PauseBursts);
            assert_eq!(w.idle_unit(IdleFill::EmptyMat), w.idle_step());
            let (mut a, mut p) = (Vec::new(), Vec::new());
            assert_eq!(
                idle_fill(&w, IdleFill::EmptyMat, 24, &mut a),
                idle_fill(&w, IdleFill::PauseBursts, 24, &mut p)
            );
            assert_eq!(a, p);
        }
        assert_eq!(IdleFill::EmptyMat.on(&thd), IdleFill::EmptyMat);
        assert_eq!(IdleFill::EmptyMat.name(), "empty MAT frames");
    }

    /// On HBR a rewind takes back whole runs of 64 frames: alsa-lib's iec958 plugin moves its
    /// channel-status position 4 IEC 60958 frames a PCM frame forward but 1 back, so a rewind
    /// of n shifts the 192-frame block by 3n, none when n is a multiple of 64. A MAT burst is
    /// 60 such runs; the 2-channel formats have no such rule.
    #[test]
    fn hbr_rewinds_keep_the_channel_status_block_in_place() {
        let thd = wire_format(Codec::TrueHd, 48000).unwrap();
        let a = thd.rewind_align();
        assert_eq!(a, 64);
        assert_eq!(thd.burst_bytes().map(|b| b / thd.frame_bytes()), Some(3840));
        assert_eq!(3840 % a, 0);
        for n in (0..1000).map(|k| k * a) {
            // the plugin's counter after writing w frames then rewinding n, against the right one
            let w = 100_000u64;
            let plugin = (4 * w + 192 - n % 192) % 192;
            assert_eq!(plugin, 4 * (w - n) % 192, "n = {n}");
        }
        for c in [Codec::Ac3, Codec::Eac3, Codec::Dts] {
            let w = wire_format(c, 48000).unwrap();
            assert_eq!((w.rewind_align(), w.idle_step()), (1, w.pause_period()));
        }
    }

    #[test]
    fn wire_rates_and_channels_per_codec() {
        let ac3 = wire_format(Codec::Ac3, 48000).unwrap();
        assert_eq!((ac3.rate, ac3.channels, ac3.aes3), (48000, 2, 0x02));
        let ac3 = wire_format(Codec::Ac3, 44100).unwrap();
        assert_eq!((ac3.rate, ac3.aes3), (44100, 0x00));
        let eac3 = wire_format(Codec::Eac3, 48000).unwrap();
        assert_eq!((eac3.rate, eac3.channels, eac3.aes3), (192000, 2, 0x0e));
        let eac3 = wire_format(Codec::Eac3, 44100).unwrap();
        assert_eq!((eac3.rate, eac3.aes3), (176400, 0x0c));
        // E-AC3 at 32 kHz needs 128 kHz, which the Pi's HDMI doesn't list
        assert_eq!(wire_format(Codec::Eac3, 32000), None);
        let thd = wire_format(Codec::TrueHd, 48000).unwrap();
        assert_eq!((thd.rate, thd.channels, thd.aes3), (192000, 8, 0x09));
        assert!(thd.hbr());
        let thd = wire_format(Codec::TrueHd, 96000).unwrap();
        assert_eq!((thd.rate, thd.aes3), (192000, 0x09));
        let thd = wire_format(Codec::TrueHd, 44100).unwrap();
        assert_eq!((thd.rate, thd.channels, thd.aes3), (176400, 8, 0x8d));
        let ma = wire_format(Codec::DtsHd { hd_ma: true }, 48000).unwrap();
        assert_eq!(
            (ma.rate, ma.channels, ma.aes3, ma.dtshd_rate),
            (192000, 8, 0x09, 768000)
        );
        let hra = wire_format(Codec::DtsHd { hd_ma: false }, 48000).unwrap();
        assert_eq!(
            (hra.rate, hra.channels, hra.dtshd_rate),
            (192000, 2, 192000)
        );
        assert_eq!(wire_format(Codec::Ac3, 8000), None);
    }

    #[test]
    fn channel_status_and_device() {
        let ac3 = wire_format(Codec::Ac3, 48000).unwrap();
        assert_eq!(ac3.channel_status(), [0x06, 0x82, 0x00, 0x02]);
        assert_eq!(
            ac3.alsa_device("hdmi:CARD=vc4hdmi0,DEV=0"),
            "hdmi:CARD=vc4hdmi0,DEV=0,AES0=0x06,AES1=0x82,AES2=0x00,AES3=0x02"
        );
        let thd = wire_format(Codec::TrueHd, 48000).unwrap();
        assert_eq!(thd.channel_status(), [0x06, 0x82, 0x00, 0x09]);
        assert_eq!(thd.frame_bytes(), 16);
        assert_eq!(thd.burst_bytes(), Some(61440));
        // 61440 bytes = 3840 frames of 8 channels = 20 ms at 192 kHz
        assert_eq!(61440 / thd.frame_bytes() * 1000 / thd.rate as usize, 20);
    }

    /// A burst built the way spdifenc writes it (Pa, Pb, Pc, Pd as LE words, payload,
    /// zero padding to the period).
    fn burst(pc: u16, pd: u16, payload: usize, total: usize) -> Vec<u8> {
        let mut b = Vec::with_capacity(total);
        for w in [SYNC_PA, SYNC_PB, pc, pd] {
            b.extend_from_slice(&w.to_le_bytes());
        }
        b.extend((0..payload).map(|i| i as u8));
        b.resize(total, 0);
        b
    }

    #[test]
    fn bursts_as_the_muxer_writes_them() {
        let ac3 = wire_format(Codec::Ac3, 48000).unwrap();
        // a 448 kb/s AC3 frame is 1792 bytes: Pd in bits; bitstream mode 0
        let b = burst(0x0001, 1792 * 8, 1792, 6144);
        assert_eq!(&b[..8], &[0x72, 0xf8, 0x1f, 0x4e, 0x01, 0x00, 0x00, 0x38]);
        let h = check_burst(&ac3, &b).unwrap();
        assert_eq!((h.data_type, h.type_info, h.payload_bytes()), (1, 0, 1792));
        // bitstream mode 7 in Pc's high byte
        assert_eq!(
            check_burst(&ac3, &burst(0x0701, 1792 * 8, 1792, 6144))
                .unwrap()
                .type_info,
            7
        );

        let eac3 = wire_format(Codec::Eac3, 48000).unwrap();
        let h = check_burst(&eac3, &burst(0x0015, 2560, 2560, 24576)).unwrap();
        assert_eq!(h.payload_bytes(), 2560); // Pd in bytes for E-AC3

        let thd = wire_format(Codec::TrueHd, 48000).unwrap();
        let h = check_burst(&thd, &burst(0x0016, 61424, 61424, 61440)).unwrap();
        assert_eq!(h.payload_bytes(), 61424);
    }

    #[test]
    fn bad_bursts_are_reported() {
        let ac3 = wire_format(Codec::Ac3, 48000).unwrap();
        assert_eq!(check_burst(&ac3, &[0x72, 0xf8]), Err(BurstError::Short(2)));
        assert_eq!(check_burst(&ac3, &[0u8; 6144]), Err(BurstError::NoSync));
        assert_eq!(
            check_burst(&ac3, &burst(0x0015, 100, 100, 6144)),
            Err(BurstError::UnexpectedType {
                got: 0x15,
                codec: Codec::Ac3
            })
        );
        assert_eq!(
            check_burst(&ac3, &burst(0x0001, 800, 100, 6000)),
            Err(BurstError::WrongSize {
                got: 6000,
                want: 6144
            })
        );
        assert_eq!(
            check_burst(&ac3, &burst(0x0001, 0xffff, 100, 6144)),
            Err(BurstError::PayloadTooLong {
                payload: 8192,
                burst: 6144
            })
        );
    }

    /// An ELD as the vc4 HDMI driver exposes it: version 2, name "AVR", three SADs.
    fn sample_eld(sads: &[[u8; 3]]) -> Vec<u8> {
        let mut e = vec![0u8; 20];
        e[0] = 2 << 3;
        e[2] = 0x10;
        e[4] = (1 << 5) | 3; // CEA EDID version 1, name length 3
        e[5] = (sads.len() as u8) << 4;
        e[7] = 0x4f; // FL/FR, LFE, FC, RL/RR, RLC/RRC: 7.1
        e.extend_from_slice(b"AVR");
        for s in sads {
            e.extend_from_slice(s);
        }
        e.resize(e.len() + 8, 0);
        e
    }

    #[test]
    fn eld_gates_the_formats() {
        // AC3 6ch, E-AC3 8ch with JOC, MAT 8ch
        let eld = Eld::parse(&sample_eld(&[
            [0x15, 0x07, 0x50],
            [0x57, 0x06, 0x01],
            [0x67, 0x54, 0x01],
        ]))
        .unwrap();
        assert_eq!(eld.version, 2);
        assert_eq!(eld.monitor_name, "AVR");
        assert_eq!(eld.speakers, 0x4f);
        assert_eq!(eld.sads.len(), 3);
        assert!(eld.supports(&wire_format(Codec::Ac3, 48000).unwrap()));
        assert!(eld.supports(&wire_format(Codec::Eac3, 48000).unwrap()));
        assert!(eld.supports(&wire_format(Codec::TrueHd, 48000).unwrap()));
        assert!(!eld.supports(&wire_format(Codec::Dts, 48000).unwrap()));
        assert!(eld.atmos());
        assert_eq!(
            eld.sads[2].to_string(),
            "MAT (TrueHD) 8ch 48/96/192 kHz (byte3 0x01)"
        );

        // a TV that takes AC3 only
        let tv = Eld::parse(&sample_eld(&[[0x11, 0x07, 0x50]])).unwrap();
        assert!(tv.supports(&wire_format(Codec::Ac3, 48000).unwrap()));
        assert!(!tv.supports(&wire_format(Codec::TrueHd, 48000).unwrap()));
        assert!(!tv.atmos());
    }

    #[test]
    fn eld_errors() {
        assert_eq!(Eld::parse(&[]), Err(EldError::Empty));
        assert_eq!(Eld::parse(&[0u8; 64]), Err(EldError::Empty));
        assert_eq!(Eld::parse(&[0x10, 1, 2]), Err(EldError::TooShort(3)));
        let mut bad = sample_eld(&[]);
        bad[0] = 5 << 3;
        assert_eq!(Eld::parse(&bad), Err(EldError::BadVersion(5)));
        // says 4 SADs but holds one
        let mut short = sample_eld(&[[0x15, 0x07, 0x50]]);
        short[5] = 4 << 4;
        short.truncate(26);
        assert!(matches!(Eld::parse(&short), Err(EldError::TooShort(_))));
    }

    #[test]
    fn preference_order() {
        let mut c = vec![Codec::Ac3, Codec::TrueHd, Codec::Eac3, Codec::Dts];
        c.sort_by_key(|c| std::cmp::Reverse(preference(*c)));
        assert_eq!(c, vec![Codec::TrueHd, Codec::Eac3, Codec::Ac3, Codec::Dts]);
    }

    /// The ELD's limits on the PCM as the Pi's kernel applies them (pcm_drm_eld.c).
    #[test]
    fn the_kernel_takes_what_the_eld_allows() {
        let eld = |sads: &[[u8; 3]]| Eld {
            version: 2,
            monitor_name: "TV".into(),
            sads: sads.iter().map(|b| Sad::from_bytes(*b)).collect(),
            speakers: 0x01,
        };
        let lpcm2 = [0x09, 0x07, 0x07]; // LPCM 2 ch 32/44.1/48
        let ac3 = [0x15, 0x07, 0x50]; // AC-3 6 ch 32/44.1/48
        let eac3 = [0x57, 0x06, 0x01]; // E-AC-3 8 ch 44.1/48
        let mat48 = [0x67, 0x54, 0x01]; // MAT 8 ch 48/96/192
        let wire = |c, r| wire_format(c, r).expect("a wire format");
        // a Dolby TV: AC-3, E-AC-3 and TrueHD at 48 kHz all open
        let tv = eld(&[lpcm2, ac3, eac3, mat48]);
        for (c, r) in [
            (Codec::Ac3, 48000),
            (Codec::Ac3, 44100),
            (Codec::Eac3, 48000),
            (Codec::Eac3, 44100),
            (Codec::TrueHd, 48000),
        ] {
            assert!(tv.kernel_takes(&wire(c, r)), "{c:?} {r}");
        }
        // TrueHD at 44.1 kHz is 176.4 kHz 8 ch: MAT listed at 48/96/192 only allows 192
        assert!(!tv.kernel_takes(&wire(Codec::TrueHd, 44100)));
        let mat_both = [0x67, 0x7f, 0x01];
        assert!(eld(&[lpcm2, mat_both]).kernel_takes(&wire(Codec::TrueHd, 44100)));
        // a stereo TV with AC-3 only: no 192 kHz, no 8 channels
        let stereo = eld(&[lpcm2, ac3]);
        assert!(stereo.kernel_takes(&wire(Codec::Ac3, 48000)));
        assert!(!stereo.kernel_takes(&wire(Codec::Eac3, 48000)));
        assert!(!stereo.kernel_takes(&wire(Codec::TrueHd, 48000)));
        // 8 ch LPCM at 192 kHz opens any HBR format, as the kernel doesn't look at formats
        let lpcm8 = [0x0f, 0x7f, 0x07];
        assert!(eld(&[lpcm8]).kernel_takes(&wire(Codec::TrueHd, 48000)));
        // an ELD without SADs: 32 to 48 kHz, 2 channels
        assert!(eld(&[]).kernel_takes(&wire(Codec::Ac3, 48000)));
        assert!(!eld(&[]).kernel_takes(&wire(Codec::Eac3, 48000)));
    }
    /// The DTS-HD rates the `spdif` muxer accepts: only a 48 kHz core makes a repetition
    /// period it takes at 768 or 192 kHz. The old table gave a 44.1 kHz or 32 kHz core the same
    /// `dtshd_rate`, so the muxer refused every packet ("impossible repetition period").
    #[test]
    fn dts_hd_goes_out_only_with_a_48_khz_core() {
        for rate in [48000, 96000, 192000] {
            let ma = wire_format(Codec::DtsHd { hd_ma: true }, rate).expect("MA");
            assert_eq!(
                (ma.rate, ma.channels, ma.aes3, ma.dtshd_rate),
                (192000, 8, 0x09, 768000)
            );
            assert_eq!(dtshd_period(ma.dtshd_rate, 48000, 512), (8192, true));
            let hra = wire_format(Codec::DtsHd { hd_ma: false }, rate).expect("HRA");
            assert_eq!(dtshd_period(hra.dtshd_rate, 48000, 512), (2048, true));
        }
        // what the old table sent for these cores, and what the muxer made of it
        assert_eq!(dtshd_period(768000, 44100, 512), (8916, false));
        assert_eq!(dtshd_period(192000, 44100, 512), (2229, false));
        assert_eq!(dtshd_period(768000, 32000, 512), (12288, false));
        for rate in [44100, 88200, 176400, 32000] {
            for hd_ma in [true, false] {
                assert_eq!(
                    wire_format(Codec::DtsHd { hd_ma }, rate),
                    None,
                    "{rate} Hz MA {hd_ma}"
                );
            }
        }
        // the core instead, at the core's own rate (a 96 kHz stream has a 48 kHz core)
        let core =
            |r| wire_format(Codec::Dts, r).map(|w| (w.rate, w.channels, w.aes3, w.dtshd_rate));
        assert_eq!(core(44100), Some((44100, 2, 0x00, 0)));
        assert_eq!(core(88200), Some((44100, 2, 0x00, 0)));
        assert_eq!(core(96000), Some((48000, 2, 0x02, 0)));
        assert_eq!(core(32000), Some((32000, 2, 0x03, 0)));
        assert_eq!(dts_core_rate(192000), 48000);
    }

    /// LPCM as the sink lists it and as the kernel opens it.
    #[test]
    fn lpcm_rates_and_channels_from_the_eld() {
        let eld = Eld {
            version: 2,
            monitor_name: "AVR".into(),
            sads: vec![
                Sad::from_bytes([0x0f, 0x7f, 0x07]), // LPCM 8 ch 32-192
                Sad::from_bytes([0x09, 0x07, 0x07]), // LPCM 2 ch 32-48
            ],
            speakers: 0x4f,
        };
        assert!(eld.lists_pcm(192000, 8) && eld.kernel_allows(192000, 8));
        assert!(eld.lists_pcm(44100, 6));
        // a TV with stereo LPCM only, up to 48 kHz
        let tv = Eld {
            sads: vec![Sad::from_bytes([0x09, 0x07, 0x07])],
            ..eld.clone()
        };
        assert!(tv.lists_pcm(48000, 2) && !tv.lists_pcm(48000, 6));
        assert!(!tv.lists_pcm(96000, 2) && !tv.kernel_allows(96000, 2));
        assert!(!tv.kernel_allows(48000, 6));
        // no LPCM descriptor at all: basic audio
        let none = Eld {
            sads: vec![Sad::from_bytes([0x15, 0x07, 0x50])],
            ..eld
        };
        assert!(none.lists_pcm(48000, 2) && none.lists_pcm(32000, 2));
        assert!(!none.lists_pcm(96000, 2) && !none.lists_pcm(48000, 6));
    }
}
