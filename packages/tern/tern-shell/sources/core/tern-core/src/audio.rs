// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Which audio stream of a file goes out, and as what: a pure function of the streams, the
//! settings and the sink's ELD.
//!
//! Each stream can go out in up to two ways:
//! - **passed through** (IEC 61937) when its passthrough is on (the settings' Audio group, or
//!   `TERN_PASSTHROUGH`), the Pi 5's HDMI takes an IEC 61937 rate for it, and the sink's ELD
//!   lists it at a rate and channel count the kernel's HDMI audio driver then opens
//!   (`TERN_ELD_CHECK`); the ELD wins over the settings. A DTS-HD stream that can't go as
//!   DTS-HD (its switch off, the sink without DTS-HD, a core not at 48 kHz) goes as its DTS
//!   core when DTS can;
//! - **decoded** by FFmpeg to LPCM ([`crate::pcm::plan`]: the channels and rate the sink takes,
//!   downmixed when it has fewer speakers), whenever FFmpeg has a decoder for it (DTS Express
//!   can only be decoded). The passthrough switches choose passing through over decoding.
//!
//! A file whose streams can do neither plays its video silent, saying why. Main tracks come
//! before commentary, audio description and tracks for the hearing or visually impaired (the
//! file's dispositions, or a title saying so), which are chosen only when nothing else plays.
//! Then:
//! 1. the language: earliest in `TERN_AUDIO_LANG` wins (all match when it is `any`, the
//!    default: no language is assumed);
//! 2. the quality of what reaches the sink, in tiers ([`Rank`]): lossless passthrough (TrueHD,
//!    DTS-HD MA), then lossless decoded with more than two channels delivered, then lossy
//!    passthrough (E-AC3, DTS-HD HRA, DTS, AC3), then everything else decoded. Within a
//!    passthrough tier the format, then more channels, as before decoding existed; within a
//!    decoded tier the channels delivered, then lossless over lossy and the codec;
//! 3. Atmos (passed through only: decoding keeps the bed, not the objects);
//! 4. the file's default flag (after the quality, also with no language preference: a file's
//!    default is often its compatible AC-3 track, not its best one);
//! 5. the lowest index; for one stream, passing through before decoding.
//!
//! So a DTS-HD MA track decoded to 5.1 or 7.1 LPCM beats a lossy AC-3 one passed through in
//! the same language, while on a TV that takes only stereo LPCM the AC-3 passthrough wins
//! (it keeps its channels for the TV or the sound bar behind it). With no track in a wanted
//! language: the default-flagged one (lowest index), else the first.

use std::fmt;

use crate::iec61937::{self, Codec, Eld, WireFormat};
use crate::language;
use crate::pcm::{self, PcmPlan};
use crate::settings::Settings;
use crate::status::{AudioDelivery, AudioInfo, AudioTrackInfo};

/// An audio stream as the file declares it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioStream {
    pub index: usize,
    /// FFmpeg's codec name ("truehd", "aac").
    pub name: String,
    /// The codec when it can go out as IEC 61937.
    pub codec: Option<Codec>,
    /// FFmpeg has a decoder for it (it can go out as LPCM).
    pub decodable: bool,
    pub rate: u32,
    pub channels: u8,
    /// The channel layout as FFmpeg's native mask (`AV_CH_*`), 0 when the file doesn't say.
    pub channel_mask: u64,
    pub atmos: bool,
    /// The file marks it as the default track.
    pub default: bool,
    /// The language tag as the file has it ("eng", "ger", "en-US"); empty when none.
    pub language: String,
    /// The track's title; empty when none.
    pub title: String,
    /// Dispositions: a commentary, an audio description (for the visually impaired), meant
    /// for the hearing impaired, for the visually impaired.
    pub commentary: bool,
    pub descriptions: bool,
    pub hearing_impaired: bool,
    pub visual_impaired: bool,
}

impl AudioStream {
    /// Whether the codec is lossless (decoded, the samples are the master's).
    pub fn lossless(&self) -> bool {
        matches!(
            self.codec,
            Some(Codec::TrueHd | Codec::DtsHd { hd_ma: true })
        ) || matches!(
            self.name.as_str(),
            "truehd" | "mlp" | "flac" | "alac" | "tta" | "ape" | "wavpack" | "tak"
        ) || (self.name.starts_with("pcm_")
            && !matches!(self.name.as_str(), "pcm_mulaw" | "pcm_alaw" | "pcm_vidc"))
    }

    /// The channels in FFmpeg's order, as the file declares them.
    pub fn layout(&self) -> Vec<i32> {
        pcm::source_layout(self.channel_mask, self.channels)
    }

    /// A commentary track: by its disposition, else by its title (the rule [`Self::special`]
    /// passes it over by).
    pub fn is_commentary(&self) -> bool {
        self.commentary || self.commentary_by_title()
    }

    /// An audio description track: by its disposition, else by its title (as
    /// [`Self::special`]).
    pub fn is_descriptions(&self) -> bool {
        self.descriptions || self.descriptions_by_title()
    }

    fn commentary_by_title(&self) -> bool {
        self.title.to_lowercase().contains("commentary")
    }

    fn descriptions_by_title(&self) -> bool {
        let title = self.title.to_lowercase();
        title.contains("audio description") || title.contains("descriptive")
    }

    /// Why this is not a main track, when it isn't: from the dispositions, else the title.
    pub fn special(&self) -> Option<&'static str> {
        if self.commentary {
            return Some("commentary");
        }
        if self.descriptions {
            return Some("audio description");
        }
        if self.visual_impaired {
            return Some("for the visually impaired");
        }
        if self.hearing_impaired {
            return Some("for the hearing impaired");
        }
        if self.commentary_by_title() {
            return Some("commentary (by its title)");
        }
        if self.descriptions_by_title() {
            return Some("audio description (by its title)");
        }
        None
    }
}

impl fmt::Display for AudioStream {
    /// `#2 truehd eng 48000 Hz 8 ch Atmos, default, "English Atmos"`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "#{} {} {} {} Hz {} ch",
            self.index,
            self.name,
            if self.language.is_empty() {
                "(no language)"
            } else {
                &self.language
            },
            self.rate,
            self.channels
        )?;
        if self.atmos {
            f.write_str(" Atmos")?;
        }
        let mut flags = Vec::new();
        if self.default {
            flags.push("default");
        }
        if self.commentary {
            flags.push("commentary");
        }
        if self.descriptions {
            flags.push("descriptions");
        }
        if self.hearing_impaired {
            flags.push("hearing impaired");
        }
        if self.visual_impaired {
            flags.push("visually impaired");
        }
        for flag in flags {
            write!(f, ", {flag}")?;
        }
        if !self.title.is_empty() {
            write!(f, ", {:?}", self.title)?;
        }
        Ok(())
    }
}

/// The name of a codec in `TERN_PASSTHROUGH`.
pub fn setting_name(codec: Codec) -> &'static str {
    match codec {
        Codec::Ac3 => "ac3",
        Codec::Eac3 => "eac3",
        Codec::TrueHd => "truehd",
        Codec::Dts => "dts",
        Codec::DtsHd { .. } => "dtshd",
    }
}

/// How good a format is, higher better: lossless first.
pub fn format_rank(codec: Codec) -> u8 {
    match codec {
        Codec::TrueHd => 6,
        Codec::DtsHd { hd_ma: true } => 5,
        Codec::Eac3 => 4,
        Codec::DtsHd { hd_ma: false } => 3,
        Codec::Dts => 2,
        Codec::Ac3 => 1,
    }
}

/// The audio stream and how it goes out, with the status to show and the reason for the log.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioChoice {
    pub stream: Option<usize>,
    /// Passed through as this.
    pub wire: Option<WireFormat>,
    /// Decoded to this LPCM.
    pub pcm: Option<PcmPlan>,
    pub info: AudioInfo,
    /// Why this stream: one line for the log.
    pub reason: String,
}

/// How a stream goes out.
#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    Pass(WireFormat),
    Pcm(PcmPlan),
}

/// What an output is worth (module comment, step 2): higher is better, compared in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Rank {
    /// 4 lossless passthrough, 3 lossless decoded with more than two channels delivered,
    /// 2 lossy passthrough, 1 any other decoding.
    pub tier: u8,
    /// Passthrough: the format ([`format_rank`]); decoded: the channels delivered.
    pub first: u8,
    /// Passthrough: the stream's channels; decoded: the codec ([`decode_rank`]).
    pub second: u8,
}

/// How good a decoded codec is, higher better: lossless, then the multichannel cinema codecs,
/// then the others.
pub fn decode_rank(s: &AudioStream) -> u8 {
    if s.lossless() {
        return 7;
    }
    match s.codec {
        Some(c) => format_rank(c),
        None if matches!(s.name.as_str(), "mp3" | "mp2" | "mp1") => 0,
        None => 1,
    }
}

/// The rank of `out` for `s`.
pub fn rank(s: &AudioStream, out: &Output) -> Rank {
    match out {
        Output::Pass(w) => {
            let lossless = matches!(w.codec, Codec::TrueHd | Codec::DtsHd { hd_ma: true });
            Rank {
                tier: if lossless { 4 } else { 2 },
                first: format_rank(w.codec),
                second: s.channels,
            }
        }
        Output::Pcm(p) => {
            let delivered = s.channels.min(p.channels);
            Rank {
                tier: if s.lossless() && delivered > 2 { 3 } else { 1 },
                first: delivered,
                second: decode_rank(s),
            }
        }
    }
}

/// Whether the stream can be passed through on this sink, and as what; `Err` says why not.
fn passable(
    s: &AudioStream,
    settings: &Settings,
    eld: Option<&Eld>,
) -> Result<WireFormat, NotPassable> {
    let Some(codec) = s.codec else {
        return Err(NotPassable::NotBitstream {
            index: s.index,
            name: s.name.clone(),
        });
    };
    let whole = match pass_as(s, codec, settings, eld) {
        Ok(w) => return Ok(w),
        Err(why) => why,
    };
    if !matches!(codec, Codec::DtsHd { .. }) {
        return Err(NotPassable::Refused { whole, core: None });
    }
    // DTS-HD that can't go as such: its DTS core, when DTS can (the muxer cuts each frame
    // to its core when `dtshd_rate` is 0)
    match pass_as(s, Codec::Dts, settings, eld) {
        Ok(w) => Ok(w),
        Err(core) => Err(NotPassable::Refused {
            whole,
            core: Some(core),
        }),
    }
}

/// `"#2 DTS: its passthrough is off"` without the `"#2 DTS: "`.
fn strip_index(why: &str) -> &str {
    why.split_once(": ").map_or(why, |(_, rest)| rest)
}

/// Why a format isn't passed through: the first of the checks it fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotPassed {
    /// Passthrough is off for every format.
    AllOff,
    /// Passthrough is off for this format.
    FormatOff,
    /// No IEC 61937 rate the HDMI output takes for the stream's rate.
    NoLinkRate,
    /// The sink's ELD doesn't list the format.
    NotListed,
    /// The ELD allows no PCM stream of this rate and channels, which the format needs.
    DriverRefuses { rate: u32, channels: u8 },
}

/// A format refused for a stream: as the log says it, "#2 DTS: its passthrough is off (...)".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PassError {
    pub index: usize,
    /// The format tried.
    pub codec: Codec,
    /// The stream's rate.
    pub rate: u32,
    pub why: NotPassed,
}

impl fmt::Display for PassError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (i, name, rate) = (self.index, self.codec.name(), self.rate);
        match self.why {
            NotPassed::AllOff => write!(
                f,
                "#{i} {name}: passthrough is off (the settings, or TERN_PASSTHROUGH)"
            ),
            NotPassed::FormatOff => write!(
                f,
                "#{i} {name}: its passthrough is off (the settings, or TERN_PASSTHROUGH)"
            ),
            NotPassed::NoLinkRate => write!(
                f,
                "#{i} {name} at {rate} Hz: no IEC 61937 rate the HDMI output takes"
            ),
            NotPassed::NotListed => write!(f, "#{i} {name}: the sink's ELD doesn't list it"),
            NotPassed::DriverRefuses {
                rate: wire_rate,
                channels,
            } => write!(
                f,
                "#{i} {name} at {rate} Hz: the sink's ELD allows no {wire_rate} Hz {channels} ch, so the HDMI audio driver would refuse it"
            ),
        }
    }
}

/// Why a stream isn't passed through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotPassable {
    /// Not a format that goes out as IEC 61937.
    NotBitstream { index: usize, name: String },
    /// Its format is refused (a DTS-HD stream: and its DTS core too).
    Refused {
        whole: PassError,
        core: Option<PassError>,
    },
}

impl NotPassable {
    /// Why, typed; none for a format that never goes out as it is.
    pub fn refusal(&self) -> Option<PassRefusal> {
        match self {
            NotPassable::NotBitstream { .. } => None,
            NotPassable::Refused { whole, core } => Some(PassRefusal {
                why: whole.why,
                core: core.map(|c| c.why),
            }),
        }
    }
}

impl fmt::Display for NotPassable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotPassable::NotBitstream { index, name } => {
                write!(f, "#{index} {name}: not a bitstream format")
            }
            NotPassable::Refused { whole, core: None } => write!(f, "{whole}"),
            NotPassable::Refused {
                whole,
                core: Some(core),
            } => write!(
                f,
                "{whole}; as its DTS core: {}",
                strip_index(&core.to_string())
            ),
        }
    }
}

/// Why a bitstream stream isn't passed through, typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PassRefusal {
    pub why: NotPassed,
    /// DTS-HD: why its DTS core can't go either.
    pub core: Option<NotPassed>,
}

/// Why a stream can't be decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotDecoded {
    NoDecoder,
    NoChannelsOrRate,
    TooManyChannels { max: u8 },
}

/// A stream that can't be decoded, as the log says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodeError {
    pub index: usize,
    pub name: String,
    pub channels: u8,
    pub why: NotDecoded,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (i, name) = (self.index, &self.name);
        match self.why {
            NotDecoded::NoDecoder => write!(f, "#{i} {name}: FFmpeg has no decoder for it"),
            NotDecoded::NoChannelsOrRate => {
                write!(f, "#{i} {name}: no channels or rate in the file")
            }
            NotDecoded::TooManyChannels { max } => write!(
                f,
                "#{i} {name}: {} channels, more than Tern decodes ({max})",
                self.channels
            ),
        }
    }
}

/// Whether a stream can play here, and how: what [`choose_audio`] would do with it alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Playable {
    /// Passed through in this wire format; a DTS-HD stream going as its DTS core says why
    /// not whole.
    Passthrough {
        wire: WireFormat,
        not_whole: Option<NotPassed>,
    },
    /// Decoded; why not passed through, for a bitstream format refused.
    Decoded { not_passed: Option<PassRefusal> },
    /// Neither.
    No {
        not_passed: Option<PassRefusal>,
        not_decoded: NotDecoded,
    },
}

/// Whether and how `s` can play on this sink with these settings.
pub fn playable(s: &AudioStream, settings: &Settings, eld: Option<&Eld>) -> Playable {
    let pass = passable(s, settings, eld);
    if let (Err(no), Err(dec)) = (&pass, decoded(s, eld)) {
        return Playable::No {
            not_passed: no.refusal(),
            not_decoded: dec.why,
        };
    }
    let alone = choose_audio(std::slice::from_ref(s), settings, eld);
    match alone.wire {
        Some(wire) => Playable::Passthrough {
            wire,
            not_whole: s
                .codec
                .filter(|&c| c != wire.codec)
                .and_then(|c| pass_as(s, c, settings, eld).err())
                .map(|e| e.why),
        },
        None => Playable::Decoded {
            not_passed: pass.err().and_then(|e| e.refusal()),
        },
    }
}

/// The file's audio tracks, each with whether and how it can play here.
pub fn tracks(
    streams: &[AudioStream],
    settings: &Settings,
    eld: Option<&Eld>,
) -> Vec<AudioTrackInfo> {
    streams
        .iter()
        .map(|s| AudioTrackInfo {
            stream: s.clone(),
            playable: playable(s, settings, eld),
        })
        .collect()
}

fn pass_as(
    s: &AudioStream,
    codec: Codec,
    settings: &Settings,
    eld: Option<&Eld>,
) -> Result<WireFormat, PassError> {
    let refused = |why| PassError {
        index: s.index,
        codec,
        rate: s.rate,
        why,
    };
    if !settings.passes(setting_name(codec)) {
        return Err(refused(if settings.passthrough.is_empty() {
            NotPassed::AllOff
        } else {
            NotPassed::FormatOff
        }));
    }
    let Some(wire) = iec61937::wire_format(codec, s.rate) else {
        return Err(refused(NotPassed::NoLinkRate));
    };
    if settings.eld_check
        && let Some(eld) = eld
        && !eld.supports(&wire)
    {
        return Err(refused(NotPassed::NotListed));
    }
    if settings.eld_check
        && let Some(eld) = eld
        && !eld.kernel_takes(&wire)
    {
        return Err(refused(NotPassed::DriverRefuses {
            rate: wire.rate,
            channels: wire.channels,
        }));
    }
    Ok(wire)
}

/// The LPCM the stream decodes to on this sink; `Err` when FFmpeg can't decode it.
fn decoded(s: &AudioStream, eld: Option<&Eld>) -> Result<PcmPlan, DecodeError> {
    let refused = |why| DecodeError {
        index: s.index,
        name: s.name.clone(),
        channels: s.channels,
        why,
    };
    if !s.decodable {
        return Err(refused(NotDecoded::NoDecoder));
    }
    if s.channels == 0 || s.rate == 0 {
        return Err(refused(NotDecoded::NoChannelsOrRate));
    }
    if usize::from(s.channels) > pcm::MAX_SOURCE_CHANNELS {
        return Err(refused(NotDecoded::TooManyChannels {
            max: u8::try_from(pcm::MAX_SOURCE_CHANNELS).unwrap_or(u8::MAX),
        }));
    }
    Ok(pcm::plan(&s.layout(), s.rate, eld))
}

fn ordinal(n: usize) -> String {
    let suffix = match (n % 10, n % 100) {
        (1, 11) | (2, 12) | (3, 13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// One way a stream can go out, and why it isn't passed through when it is decoded.
#[derive(Clone)]
struct Candidate<'a> {
    s: &'a AudioStream,
    out: Output,
    /// Decoded: why it isn't passed through (empty for formats that never are).
    not_passed: String,
}

impl Candidate<'_> {
    /// The sort key, smallest best, after the language.
    fn key(&self) -> impl Ord + use<> {
        let r = rank(self.s, &self.out);
        let atmos = matches!(self.out, Output::Pass(_)) && self.s.atmos;
        (
            std::cmp::Reverse(r),
            std::cmp::Reverse(atmos),
            !self.s.default,
            self.s.index,
            matches!(self.out, Output::Pcm(_)),
        )
    }

    fn describe(&self) -> String {
        match &self.out {
            Output::Pass(w) if Some(w.codec) != self.s.codec => {
                format!("passed through as its DTS core ({w})")
            }
            Output::Pass(w) => format!("passed through as {w}"),
            Output::Pcm(p) => format!("decoded to {p}"),
        }
    }
}

/// Chooses the stream and its output (module comment). With none, the file plays silent and
/// `info.note` says why.
pub fn choose_audio(
    streams: &[AudioStream],
    settings: &Settings,
    eld: Option<&Eld>,
) -> AudioChoice {
    let mut notes = Vec::new();
    let mut candidates: Vec<Candidate> = Vec::new();
    for s in streams {
        let pass = passable(s, settings, eld);
        let dec = decoded(s, eld);
        let not_passed = match &pass {
            Ok(_) => String::new(),
            Err(_) if s.codec.is_none() => String::new(),
            Err(why) => why.to_string(),
        };
        if let Ok(w) = pass {
            candidates.push(Candidate {
                s,
                out: Output::Pass(w),
                not_passed: String::new(),
            });
        }
        match dec {
            Ok(p) => candidates.push(Candidate {
                s,
                out: Output::Pcm(p),
                not_passed,
            }),
            Err(why) if candidates.iter().all(|c| c.s.index != s.index) => {
                let pass_why = passable(s, settings, eld)
                    .err()
                    .map(|e| e.to_string())
                    .unwrap_or_default();
                notes.push(if s.codec.is_some() {
                    format!("{pass_why}; {}", strip_index(&why.to_string()))
                } else {
                    why.to_string()
                });
            }
            Err(_) => {}
        }
    }
    if candidates.is_empty() {
        let first = streams.first();
        return AudioChoice {
            stream: None,
            wire: None,
            pcm: None,
            info: AudioInfo {
                codec: first.map(|s| s.name.clone()).unwrap_or_default(),
                language: first.map(|s| s.language.clone()).unwrap_or_default(),
                stream_rate: first.map_or(0, |s| s.rate),
                stream_channels: first.map_or(0, |s| s.channels),
                note: if streams.is_empty() {
                    "no audio stream".into()
                } else {
                    format!("no sound: {}", notes.join("; "))
                },
                ..AudioInfo::default()
            },
            reason: if streams.is_empty() {
                "the file has no audio stream".into()
            } else {
                "no stream can be passed through or decoded".into()
            },
        };
    }

    // main tracks first; the others only when nothing else can play
    let main: Vec<Candidate> = candidates
        .iter()
        .filter(|c| c.s.special().is_none())
        .cloned()
        .collect();
    let mut why = Vec::new();
    let pool = if main.is_empty() {
        why.push("only commentary or description tracks can play".to_string());
        candidates.clone()
    } else {
        let mut skipped: Vec<String> = candidates
            .iter()
            .filter_map(|c| c.s.special().map(|w| format!("#{} {w}", c.s.index)))
            .collect();
        skipped.dedup();
        if !skipped.is_empty() {
            why.push(format!("passed over {}", skipped.join(", ")));
        }
        main
    };

    let prefs = &settings.audio_languages;
    let lang_rank = |s: &AudioStream| -> Option<usize> {
        if prefs.is_empty() {
            return Some(0);
        }
        let tag = language::canonical(&s.language)?;
        prefs.iter().position(|p| *p == tag)
    };
    let matching: Vec<(usize, &Candidate)> = pool
        .iter()
        .filter_map(|c| lang_rank(c.s).map(|r| (r, c)))
        .collect();
    let best = matching.iter().min_by_key(|(r, c)| (*r, c.key()));
    let chosen: &Candidate = match best {
        Some(&(r, c)) => {
            let mut rivals: Vec<usize> = matching
                .iter()
                .filter(|(q, _)| *q == r)
                .map(|(_, c)| c.s.index)
                .collect();
            rivals.dedup();
            let lang = if prefs.is_empty() {
                "no language preference (TERN_AUDIO_LANG=any)".to_string()
            } else {
                format!(
                    "language {} ({} of {} wanted)",
                    prefs[r],
                    ordinal(r + 1),
                    prefs.len()
                )
            };
            why.insert(
                0,
                if rivals.len() > 1 {
                    format!(
                        "{lang}; the best of {} such tracks: {}",
                        rivals.len(),
                        rank_words(c)
                    )
                } else {
                    lang
                },
            );
            c
        }
        None => {
            let wanted = prefs.join(", ");
            // a track in the language that can't play (no decoder) is no help
            let unplayable: Vec<String> = streams
                .iter()
                .filter(|s| lang_rank(s).is_some())
                .filter(|s| !candidates.iter().any(|c| c.s.index == s.index))
                .map(|s| format!("#{}", s.index))
                .collect();
            let wanted = if unplayable.is_empty() {
                format!("no track in {wanted}")
            } else {
                format!(
                    "no playable track in {wanted} ({} can't play)",
                    unplayable.join(", ")
                )
            };
            let default = pool.iter().filter(|c| c.s.default).map(|c| c.s.index).min();
            let (index, what) = match default {
                Some(i) => (i, format!("{wanted}: the file's default track")),
                None => (
                    pool.iter()
                        .map(|c| c.s.index)
                        .min()
                        .unwrap_or(candidates[0].s.index),
                    format!("{wanted} and none marked default: the first one"),
                ),
            };
            why.insert(0, what);
            // that stream's best output
            pool.iter()
                .filter(|c| c.s.index == index)
                .min_by_key(|c| c.key())
                .unwrap_or(&candidates[0])
        }
    };
    why.push(chosen.describe());
    let s = chosen.s;
    let mut note = Vec::new();
    match &chosen.out {
        Output::Pass(w) if Some(w.codec) != s.codec => {
            let hd = s.codec.map_or_else(String::new, |c| {
                pass_as(s, c, settings, eld)
                    .err()
                    .map_or_else(String::new, |e| strip_index(&e.to_string()).to_string())
            });
            note.push(format!("as its DTS core: {hd}"));
        }
        Output::Pcm(_) if !chosen.not_passed.is_empty() => {
            note.push(strip_index(&chosen.not_passed).to_string());
        }
        _ => {}
    }
    note.extend(notes);
    let (wire, pcm, info) = match &chosen.out {
        Output::Pass(w) => (
            Some(*w),
            None,
            AudioInfo {
                codec: w.codec.name().to_string(),
                language: s.language.clone(),
                passthrough: true,
                atmos: s.atmos,
                stream_rate: s.rate,
                stream_channels: s.channels,
                wire_rate: w.rate,
                wire_channels: w.channels,
                hbr: w.hbr(),
                note: note.join("; "),
                downmix: String::new(),
                track: Some(s.index),
                delivery: Some(AudioDelivery::Passthrough(*w)),
                failed: None,
                by_request: false,
            },
        ),
        Output::Pcm(p) => (
            None,
            Some(p.clone()),
            AudioInfo {
                codec: s
                    .codec
                    .map_or_else(|| s.name.clone(), |c| c.name().to_string()),
                language: s.language.clone(),
                passthrough: false,
                atmos: s.atmos,
                stream_rate: s.rate,
                stream_channels: s.channels,
                wire_rate: p.rate,
                wire_channels: p.channels,
                hbr: false,
                note: note.join("; "),
                downmix: p.downmix.clone(),
                track: Some(s.index),
                delivery: Some(AudioDelivery::Decoded {
                    rate: p.rate,
                    channels: p.channels,
                    downmix: p.mix,
                }),
                failed: None,
                by_request: false,
            },
        ),
    };
    AudioChoice {
        stream: Some(s.index),
        wire,
        pcm,
        info,
        reason: why.join("; "),
    }
}

/// Why a candidate ranks where it does, for the log.
fn rank_words(c: &Candidate) -> String {
    let r = rank(c.s, &c.out);
    match r.tier {
        4 => "lossless, passed through".into(),
        3 => format!("lossless, decoded to {} channels", r.first),
        2 => "passed through".into(),
        _ => format!("decoded to {} channels", r.first),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::iec61937::Sad;

    fn stream(index: usize, codec: Codec, channels: u8, language: &str) -> AudioStream {
        AudioStream {
            index,
            name: setting_name(codec).into(),
            codec: Some(codec),
            rate: 48000,
            channels,
            language: language.into(),
            ..AudioStream::default()
        }
    }

    fn eld(codes: &[(u8, u8)]) -> Eld {
        Eld {
            version: 2,
            monitor_name: "AVR".into(),
            sads: codes
                .iter()
                .map(|&(format_code, max_channels)| Sad {
                    format_code,
                    max_channels,
                    rates: 0x7f,
                    byte3: 0,
                })
                .collect(),
            speakers: 0x4f,
        }
    }

    /// The TV of the first tests on the Pi: AC-3, E-AC-3 and MLP, no DTS.
    fn tv() -> Eld {
        eld(&[(2, 6), (10, 8), (12, 8)])
    }

    fn pick(streams: &[AudioStream], settings: &Settings) -> Option<usize> {
        choose_audio(streams, settings, Some(&tv())).stream
    }

    fn with_langs(langs: &[&str]) -> Settings {
        Settings {
            audio_languages: langs.iter().map(|l| l.to_string()).collect(),
            ..Settings::default()
        }
    }

    #[test]
    fn the_english_truehd_track_over_a_default_ac3_one() {
        // the Pi on 2026-12-12: AC-3 5.1 (default, first) played instead of TrueHD Atmos eng;
        // English wanted, or no preference (the default)
        for (settings, why) in [
            (with_langs(&["eng"]), "language eng"),
            (Settings::default(), "no language preference"),
        ] {
            for other in ["und", "", "ger", "fre"] {
                let mut ac3 = stream(1, Codec::Ac3, 6, other);
                ac3.default = true;
                let mut truehd = stream(2, Codec::TrueHd, 8, "eng");
                truehd.atmos = true;
                let c = choose_audio(&[ac3, truehd], &settings, Some(&tv()));
                assert_eq!(c.stream, Some(2), "AC-3 tagged {other:?}");
                assert_eq!(c.info.codec, "TrueHD");
                assert_eq!(c.info.language, "eng");
                assert!(c.info.atmos && c.info.hbr);
                assert!(c.reason.contains(why), "{}", c.reason);
            }
        }
    }

    #[test]
    fn the_earlier_language_wins_then_the_format() {
        let streams = [
            stream(1, Codec::TrueHd, 8, "eng"),
            stream(2, Codec::Ac3, 6, "ger"),
            stream(3, Codec::Eac3, 6, "deu"),
        ];
        assert_eq!(pick(&streams, &with_langs(&["deu", "eng"])), Some(3));
        assert_eq!(pick(&streams, &with_langs(&["eng", "deu"])), Some(1));
        // a two-letter preference matches a B-form tag
        let s = Settings::from_lookup(|k| (k == "TERN_AUDIO_LANG").then(|| "de".to_string())).0;
        assert_eq!(pick(&streams, &s), Some(3));
    }

    #[test]
    fn within_a_language_more_channels_then_atmos_then_default_then_index() {
        let s = with_langs(&["eng"]);
        let mut a = stream(1, Codec::Eac3, 6, "eng");
        let b = stream(2, Codec::Eac3, 8, "eng");
        assert_eq!(pick(&[a.clone(), b.clone()], &s), Some(2));
        a.channels = 8;
        let mut b2 = b.clone();
        b2.atmos = true;
        assert_eq!(pick(&[a.clone(), b2], &s), Some(2));
        let mut b3 = b.clone();
        b3.default = true;
        assert_eq!(pick(&[a.clone(), b3], &s), Some(2));
        assert_eq!(pick(&[a, b], &s), Some(1));
    }

    #[test]
    fn commentary_and_description_only_when_nothing_else_plays() {
        let mut commentary = stream(1, Codec::TrueHd, 8, "eng");
        commentary.commentary = true;
        let mut described = stream(2, Codec::Eac3, 6, "eng");
        described.title = "English Audio Description".into();
        let mut by_title = stream(3, Codec::TrueHd, 8, "eng");
        by_title.title = "Director's Commentary".into();
        let main = stream(4, Codec::Ac3, 6, "eng");
        let all = [
            commentary.clone(),
            described.clone(),
            by_title.clone(),
            main,
        ];
        let eng = with_langs(&["eng"]);
        let c = choose_audio(&all, &eng, Some(&tv()));
        assert_eq!(c.stream, Some(4));
        assert!(
            c.reason.contains("passed over #1 commentary"),
            "{}",
            c.reason
        );
        // the main track in another language beats a commentary in the wanted one
        let original = AudioStream {
            default: true,
            ..stream(5, Codec::TrueHd, 8, "fre")
        };
        assert_eq!(pick(&[commentary.clone(), original], &eng), Some(5));
        // nothing else: the best of them
        let c = choose_audio(&[commentary, described, by_title], &eng, None);
        assert_eq!(c.stream, Some(1));
        assert!(c.reason.contains("only commentary"), "{}", c.reason);
        for (flag, s) in [
            (
                "hearing",
                AudioStream {
                    hearing_impaired: true,
                    ..AudioStream::default()
                },
            ),
            (
                "visually",
                AudioStream {
                    visual_impaired: true,
                    ..AudioStream::default()
                },
            ),
            (
                "description",
                AudioStream {
                    descriptions: true,
                    ..AudioStream::default()
                },
            ),
        ] {
            assert!(s.special().is_some_and(|w| w.contains(flag)), "{flag}");
        }
    }

    /// The flags a track carries out are the rule the choice passes tracks over by: a
    /// disposition, else the title's words ("descriptive" counts, a bare "description"
    /// doesn't).
    #[test]
    fn commentary_and_descriptions_are_what_the_choice_passes_over() {
        let titled = |title: &str| AudioStream {
            title: title.into(),
            ..stream(1, Codec::Ac3, 2, "eng")
        };
        for (s, commentary, descriptions) in [
            (titled("Descriptive Audio"), false, true),
            (titled("English audio description"), false, true),
            (titled("Description"), false, false),
            (titled("Director's Commentary"), true, false),
            (titled("English 5.1"), false, false),
            (
                AudioStream {
                    commentary: true,
                    ..titled("")
                },
                true,
                false,
            ),
            (
                AudioStream {
                    descriptions: true,
                    ..titled("")
                },
                false,
                true,
            ),
        ] {
            assert_eq!(
                (s.is_commentary(), s.is_descriptions()),
                (commentary, descriptions),
                "{:?}",
                s.title
            );
            // the choice passes over exactly these (and the impaired dispositions)
            assert_eq!(
                s.special().is_some(),
                commentary || descriptions,
                "{:?}",
                s.title
            );
        }
    }

    #[test]
    fn no_wanted_language_takes_the_default_then_the_first() {
        let mut fr = stream(1, Codec::Ac3, 6, "fre");
        let mut it = stream(2, Codec::TrueHd, 8, "ita");
        let s = with_langs(&["eng"]);
        assert_eq!(pick(&[fr.clone(), it.clone()], &s), Some(1));
        fr.default = false;
        it.default = true;
        let c = choose_audio(&[fr.clone(), it], &s, Some(&tv()));
        assert_eq!(c.stream, Some(2));
        assert!(c.reason.contains("default"), "{}", c.reason);
        // untagged streams match no language
        let und = stream(1, Codec::TrueHd, 8, "");
        let und2 = stream(2, Codec::Eac3, 6, "und");
        assert_eq!(pick(&[und, und2], &s), Some(1));
    }

    #[test]
    fn without_a_preference_the_best_format_wins() {
        let s = Settings::default();
        assert!(s.audio_languages.is_empty(), "no language is the default");
        let mut ac3 = stream(1, Codec::Ac3, 6, "ger");
        ac3.default = true;
        let truehd = stream(2, Codec::TrueHd, 8, "eng");
        let c = choose_audio(&[ac3, truehd], &s, Some(&tv()));
        assert_eq!(c.stream, Some(2));
        assert!(c.reason.contains("no language preference"), "{}", c.reason);
    }

    #[test]
    fn a_stream_the_sink_cant_take_is_never_chosen() {
        // English DTS-HD MA (passthrough on) on a TV without DTS: the German AC-3 plays
        let s = Settings {
            passthrough: vec!["ac3".into(), "dtshd".into()],
            ..with_langs(&["eng"])
        };
        let streams = [
            stream(1, Codec::DtsHd { hd_ma: true }, 8, "eng"),
            stream(2, Codec::Ac3, 6, "ger"),
            AudioStream {
                name: "aac".into(),
                codec: None,
                ..stream(3, Codec::Ac3, 2, "eng")
            },
        ];
        let c = choose_audio(&streams, &s, Some(&tv()));
        assert_eq!(c.stream, Some(2));
        assert!(
            c.info
                .note
                .contains("#1 DTS-HD MA: the sink's ELD doesn't list it")
        );
        assert!(
            c.info.note.contains("#3 aac: FFmpeg has no decoder for it"),
            "{}",
            c.info.note
        );
        // a sink without MAT: the AC-3 track instead, with two channels on the wire
        let c = choose_audio(
            &[
                stream(1, Codec::TrueHd, 8, "eng"),
                stream(2, Codec::Ac3, 6, "eng"),
            ],
            &Settings::default(),
            Some(&eld(&[(2, 6)])),
        );
        assert_eq!(c.stream, Some(2));
        assert_eq!(c.wire.map(|w| (w.rate, w.channels)), Some((48000, 2)));
    }

    #[test]
    fn wire_formats_go_with_the_choice() {
        let c = choose_audio(
            &[stream(1, Codec::TrueHd, 8, "eng")],
            &Settings::default(),
            None,
        );
        let w = c.wire.unwrap_or_else(|| panic!("a wire format"));
        assert_eq!((w.rate, w.channels, w.aes3), (192000, 8, 0x09));
        let c = choose_audio(
            &[stream(1, Codec::Eac3, 6, "eng")],
            &Settings::default(),
            None,
        );
        assert_eq!(
            c.wire.map(|w| (w.rate, w.channels, w.aes3)),
            Some((192000, 2, 0x0e))
        );
    }

    #[test]
    fn nothing_passable_plays_silent_with_a_reason() {
        let c = choose_audio(
            &[
                AudioStream {
                    name: "aac".into(),
                    codec: None,
                    ..stream(1, Codec::Ac3, 2, "eng")
                },
                stream(2, Codec::Dts, 6, "eng"),
            ],
            &Settings::default(),
            None,
        );
        assert_eq!(c.stream, None);
        assert!(!c.info.passthrough);
        assert!(c.info.note.contains("no decoder"), "{}", c.info.note);
        assert!(c.info.note.contains("TERN_PASSTHROUGH"));
        let none = choose_audio(&[], &Settings::default(), None);
        assert_eq!(none.info.note, "no audio stream");
    }

    /// Passthrough off for a format, or altogether: the choice takes a track that can play,
    /// and with none the file plays silent, saying why.
    #[test]
    fn with_passthrough_off_a_playable_track_wins_or_the_reason_is_given() {
        // DTS off in the settings: the English DTS-HD MA (default) passes over for the
        // English AC-3; then English wanted and only the German AC-3 playable
        let s = Settings {
            passthrough: vec!["ac3".into(), "eac3".into(), "truehd".into()],
            ..with_langs(&["eng"])
        };
        let dts = AudioStream {
            default: true,
            ..stream(1, Codec::DtsHd { hd_ma: true }, 8, "eng")
        };
        let dts_eld = eld(&[(2, 6), (11, 8)]);
        let c = choose_audio(
            &[dts.clone(), stream(2, Codec::Ac3, 6, "eng")],
            &s,
            Some(&dts_eld),
        );
        assert_eq!(c.stream, Some(2));
        assert!(
            c.info.note.contains("#1 DTS-HD MA: its passthrough is off"),
            "{}",
            c.info.note
        );
        assert!(
            c.info
                .note
                .contains("as its DTS core: its passthrough is off"),
            "{}",
            c.info.note
        );
        let c = choose_audio(
            &[dts.clone(), stream(2, Codec::Ac3, 6, "ger")],
            &s,
            Some(&dts_eld),
        );
        assert_eq!(c.stream, Some(2));
        assert!(
            c.reason
                .contains("no playable track in eng (#1 can't play)"),
            "{}",
            c.reason
        );
        // passthrough off altogether: silent, the overlay's line says so
        let off = Settings {
            passthrough: Vec::new(),
            ..Settings::default()
        };
        let c = choose_audio(&[dts, stream(2, Codec::Ac3, 6, "ger")], &off, None);
        assert_eq!((c.stream, c.wire), (None, None));
        assert!(!c.info.passthrough);
        assert_eq!(
            c.info.note,
            "no sound: #1 DTS-HD MA: passthrough is off (the settings, or TERN_PASSTHROUGH); \
             as its DTS core: passthrough is off (the settings, or TERN_PASSTHROUGH); \
             FFmpeg has no decoder for it; \
             #2 AC3: passthrough is off (the settings, or TERN_PASSTHROUGH); \
             FFmpeg has no decoder for it"
        );
    }

    /// The ELD's rates as the kernel applies them: TrueHD at 44.1 kHz on a sink whose MAT
    /// descriptor lists the 48 kHz family only would be refused at open, so the AC-3 plays.
    #[test]
    fn a_rate_the_kernel_would_refuse_is_passed_over() {
        let mat48 = Eld {
            version: 2,
            monitor_name: "TV".into(),
            sads: vec![
                Sad::from_bytes([0x15, 0x07, 0x50]),
                Sad::from_bytes([0x67, 0x54, 0x01]),
            ],
            speakers: 0x0f,
        };
        let truehd = AudioStream {
            rate: 44100,
            ..stream(1, Codec::TrueHd, 8, "eng")
        };
        let c = choose_audio(
            &[truehd.clone(), stream(2, Codec::Ac3, 6, "eng")],
            &Settings::default(),
            Some(&mat48),
        );
        assert_eq!(c.stream, Some(2));
        assert!(
            c.info.note.contains("allows no 176400 Hz 8 ch"),
            "{}",
            c.info.note
        );
        let at48 = stream(1, Codec::TrueHd, 8, "eng");
        let c = choose_audio(&[at48], &Settings::default(), Some(&mat48));
        assert_eq!(c.stream, Some(1));
    }

    /// The settings' format switches (detected from the EDID's audio descriptors) and the
    /// passthrough check (against the ELD the kernel makes of the same descriptors) name
    /// the same formats by the same codes.
    #[test]
    fn the_settings_formats_are_the_passthrough_formats() {
        let codecs = [
            Codec::Ac3,
            Codec::Eac3,
            Codec::TrueHd,
            Codec::Dts,
            Codec::DtsHd { hd_ma: true },
            Codec::DtsHd { hd_ma: false },
        ];
        for c in codecs {
            let (name, code, _) = crate::prefs::FORMATS
                .iter()
                .find(|(n, _, _)| *n == setting_name(c))
                .copied()
                .unwrap_or_else(|| panic!("{c:?} has a switch"));
            assert_eq!(code, c.sad_format_code(), "{name}");
        }
        assert_eq!(crate::prefs::FORMATS.len(), 5);
    }

    #[test]
    fn the_eld_check_can_be_turned_off() {
        let s = Settings {
            eld_check: false,
            ..Settings::default()
        };
        let c = choose_audio(
            &[stream(1, Codec::TrueHd, 8, "eng")],
            &s,
            Some(&eld(&[(2, 6)])),
        );
        assert_eq!(c.stream, Some(1));
    }

    #[test]
    fn streams_describe_themselves_for_the_log() {
        let mut s = stream(2, Codec::TrueHd, 8, "eng");
        s.atmos = true;
        s.default = true;
        s.title = "English Atmos".into();
        assert_eq!(
            s.to_string(),
            "#2 truehd eng 48000 Hz 8 ch Atmos, default, \"English Atmos\""
        );
        assert_eq!(ordinal(1), "1st");
        assert_eq!(ordinal(2), "2nd");
        assert_eq!(ordinal(11), "11th");
        assert_eq!(ordinal(23), "23rd");
    }
    fn decodable(mut s: AudioStream) -> AudioStream {
        s.decodable = true;
        s
    }

    /// A 7.1 receiver: DTS, DTS-HD, AC-3, LPCM 8 ch; speakers 7.1.
    fn avr() -> Eld {
        eld(&[(1, 8), (2, 6), (7, 6), (11, 8)])
    }

    /// A TV: stereo LPCM, AC-3 and E-AC-3 only, two speakers.
    fn stereo_tv() -> Eld {
        Eld {
            speakers: 0x01,
            ..eld(&[(1, 2), (2, 6), (10, 8)])
        }
    }

    /// The user's step: DTS-HD MA decoded beats a lossy AC-3 passed through in the same
    /// language, when the sink takes its channels as LPCM.
    #[test]
    fn lossless_decoded_beats_lossy_passthrough() {
        let s = Settings {
            passthrough: vec!["ac3".into(), "eac3".into(), "truehd".into()],
            ..with_langs(&["eng"])
        };
        let ma = decodable(stream(1, Codec::DtsHd { hd_ma: true }, 8, "eng"));
        let ac3 = AudioStream {
            default: true,
            ..decodable(stream(2, Codec::Ac3, 6, "eng"))
        };
        let c = choose_audio(&[ma.clone(), ac3.clone()], &s, Some(&avr()));
        assert_eq!(c.stream, Some(1), "{}", c.reason);
        let p = c.pcm.as_ref().expect("decoded");
        assert_eq!((p.channels, p.rate, p.ca), (8, 48000, 0x13));
        assert!(c.wire.is_none() && !c.info.passthrough);
        assert_eq!((c.info.wire_rate, c.info.wire_channels), (48000, 8));
        assert!(c.info.downmix.is_empty());
        assert!(
            c.info.note.contains("its passthrough is off"),
            "{}",
            c.info.note
        );
        assert!(
            c.reason.contains("lossless, decoded to 8 channels"),
            "{}",
            c.reason
        );
        // on a TV that takes stereo LPCM only, the AC-3 passthrough keeps its 5.1
        let c = choose_audio(&[ma.clone(), ac3.clone()], &s, Some(&stereo_tv()));
        assert_eq!(c.stream, Some(2), "{}", c.reason);
        assert!(c.info.passthrough);
        // lossless passthrough stays first: TrueHD passed through over MA decoded
        let thd = decodable(stream(3, Codec::TrueHd, 8, "eng"));
        let c = choose_audio(&[ma, ac3, thd], &s, Some(&eld(&[(1, 8), (2, 6), (12, 8)])));
        assert_eq!(c.stream, Some(3), "{}", c.reason);
        assert!(c.info.passthrough && c.info.hbr);
    }

    /// Passthrough off, or formats the sink can't take: decoded, never silent.
    #[test]
    fn with_passthrough_off_the_best_track_is_decoded() {
        let off = Settings {
            passthrough: Vec::new(),
            ..Settings::default()
        };
        let streams = [
            decodable(stream(1, Codec::Ac3, 6, "eng")),
            decodable(stream(2, Codec::TrueHd, 8, "eng")),
        ];
        let c = choose_audio(&streams, &off, Some(&avr()));
        assert_eq!(c.stream, Some(2), "{}", c.reason);
        assert_eq!(c.pcm.as_ref().map(|p| p.channels), Some(8));
        assert!(
            c.info.note.contains("passthrough is off"),
            "{}",
            c.info.note
        );
        // AAC, the TV in standby (no ELD): stereo PCM, not silence
        let aac = AudioStream {
            name: "aac".into(),
            codec: None,
            decodable: true,
            channels: 6,
            ..stream(1, Codec::Ac3, 6, "eng")
        };
        let c = choose_audio(std::slice::from_ref(&aac), &Settings::default(), None);
        assert_eq!(c.stream, Some(1));
        let p = c.pcm.expect("decoded");
        assert_eq!((p.channels, p.rate), (2, 48000));
        assert_eq!(c.info.downmix, "5.1 to 2.0");
        assert!(c.info.note.is_empty(), "AAC never passes: {}", c.info.note);
        // only a stream FFmpeg can't decode gives no sound
        let odd = AudioStream {
            decodable: false,
            name: "cook".into(),
            ..aac
        };
        let c = choose_audio(&[odd], &Settings::default(), None);
        assert_eq!(c.stream, None);
        assert!(
            c.info
                .note
                .starts_with("no sound: #1 cook: FFmpeg has no decoder")
        );
    }

    /// DTS-HD on a sink that takes DTS but not DTS-HD goes as its core (before, it was
    /// refused, and the file played silent or another track).
    #[test]
    fn dts_hd_falls_back_to_its_core() {
        let dts_only = eld(&[(2, 6), (7, 6)]);
        let s = Settings {
            passthrough: vec!["ac3".into(), "dts".into(), "dtshd".into()],
            ..Settings::default()
        };
        let ma = stream(1, Codec::DtsHd { hd_ma: true }, 8, "eng");
        let c = choose_audio(std::slice::from_ref(&ma), &s, Some(&dts_only));
        assert_eq!(c.stream, Some(1), "{}", c.info.note);
        let w = c.wire.expect("passed through");
        assert_eq!(
            (w.codec, w.rate, w.channels, w.dtshd_rate),
            (Codec::Dts, 48000, 2, 0)
        );
        assert_eq!(c.info.codec, "DTS");
        assert!(
            c.info
                .note
                .contains("as its DTS core: the sink's ELD doesn't list it"),
            "{}",
            c.info.note
        );
        assert!(c.reason.contains("as its DTS core"), "{}", c.reason);
        // DTS-HD switched off, DTS on: the core too
        let core_only = Settings {
            passthrough: vec!["dts".into()],
            ..Settings::default()
        };
        let c = choose_audio(std::slice::from_ref(&ma), &core_only, Some(&avr()));
        assert_eq!(c.wire.map(|w| w.codec), Some(Codec::Dts));
        // a 44.1 kHz DTS-HD stream: its core, at 44.1 kHz (the muxer can't take DTS-HD)
        let ma44 = AudioStream {
            rate: 44100,
            ..ma.clone()
        };
        let c = choose_audio(&[ma44], &s, Some(&avr()));
        let w = c.wire.expect("the core");
        assert_eq!((w.codec, w.rate, w.dtshd_rate), (Codec::Dts, 44100, 0));
        // decodable, on the 7.1 receiver: decoded lossless beats the lossy core
        let c = choose_audio(&[decodable(ma.clone())], &core_only, Some(&avr()));
        assert!(c.pcm.is_some() && c.wire.is_none(), "{}", c.reason);
        // DTS Express (no bitstream codec): decoded only
        let express = AudioStream {
            codec: None,
            name: "dts".into(),
            decodable: true,
            channels: 2,
            ..ma
        };
        let c = choose_audio(&[express], &s, Some(&avr()));
        assert!(c.wire.is_none(), "DTS Express is never passed through");
        assert_eq!(c.pcm.map(|p| p.channels), Some(2));
    }

    #[test]
    fn decoded_tracks_rank_by_channels_then_codec() {
        let s = Settings {
            passthrough: Vec::new(),
            ..with_langs(&["eng"])
        };
        let aac51 = AudioStream {
            name: "aac".into(),
            codec: None,
            ..decodable(stream(1, Codec::Ac3, 6, "eng"))
        };
        let flac20 = AudioStream {
            name: "flac".into(),
            codec: None,
            ..decodable(stream(2, Codec::Ac3, 2, "eng"))
        };
        let c = choose_audio(&[aac51.clone(), flac20.clone()], &s, Some(&avr()));
        assert_eq!(c.stream, Some(1), "5.1 over lossless stereo: {}", c.reason);
        let flac51 = AudioStream {
            channels: 6,
            ..flac20
        };
        let c = choose_audio(&[aac51, flac51.clone()], &s, Some(&avr()));
        assert_eq!(c.stream, Some(2), "{}", c.reason);
        assert!(
            c.reason.contains("lossless, decoded to 6 channels"),
            "{}",
            c.reason
        );
        // lossless or not by the codec's name
        let lossless = |name: &str| {
            AudioStream {
                name: name.into(),
                ..flac51.clone()
            }
            .lossless()
        };
        assert!(lossless("pcm_s24le") && lossless("wavpack") && lossless("alac"));
        assert!(!lossless("pcm_mulaw") && !lossless("pcm_alaw") && !lossless("aac"));
        // more channels than the binding describes: not decoded, and the file says why
        let wide = AudioStream {
            channels: 24,
            ..flac51
        };
        let c = choose_audio(&[wide], &s, Some(&avr()));
        assert_eq!(c.stream, None);
        assert!(
            c.info
                .note
                .contains("24 channels, more than Tern decodes (16)"),
            "{}",
            c.info.note
        );
    }

    /// Each track's playability, typed, as `choose_audio` would play it alone, with the
    /// reasons the log words the same as before.
    #[test]
    fn each_track_says_typed_whether_and_how_it_plays() {
        let all = Settings {
            passthrough: vec!["ac3".into(), "eac3".into(), "truehd".into(), "dts".into()],
            ..Settings::default()
        };
        // passed through
        let ac3 = stream(1, Codec::Ac3, 6, "eng");
        assert!(matches!(
            playable(&ac3, &all, Some(&tv())),
            Playable::Passthrough { wire, not_whole: None } if wire.codec == Codec::Ac3
        ));
        // DTS-HD MA as its DTS core: the sink lists DTS, not DTS-HD; not decodable here
        let ma = stream(2, Codec::DtsHd { hd_ma: true }, 8, "eng");
        let dts_tv = eld(&[(2, 6), (7, 6)]);
        let p = playable(&ma, &all, Some(&dts_tv));
        assert!(
            matches!(p, Playable::Passthrough { wire, not_whole: Some(NotPassed::FormatOff) }
                if wire.codec == Codec::Dts),
            "{p:?}"
        );
        // passthrough off: decoded, and why not passed through
        let off = Settings {
            passthrough: Vec::new(),
            ..Settings::default()
        };
        let decodable = AudioStream {
            decodable: true,
            ..stream(3, Codec::Eac3, 6, "eng")
        };
        assert_eq!(
            playable(&decodable, &off, Some(&tv())),
            Playable::Decoded {
                not_passed: Some(PassRefusal {
                    why: NotPassed::AllOff,
                    core: None
                })
            }
        );
        // neither: no decoder, and passthrough off
        let p = playable(&ac3, &off, Some(&tv()));
        assert_eq!(
            p,
            Playable::No {
                not_passed: Some(PassRefusal {
                    why: NotPassed::AllOff,
                    core: None
                }),
                not_decoded: NotDecoded::NoDecoder
            }
        );
        // not a bitstream format: no pass refusal, only why not decoded
        let flac = AudioStream {
            index: 4,
            name: "flac".into(),
            channels: 0,
            rate: 48000,
            decodable: true,
            ..AudioStream::default()
        };
        assert_eq!(
            playable(&flac, &all, None),
            Playable::No {
                not_passed: None,
                not_decoded: NotDecoded::NoChannelsOrRate
            }
        );
        // the log's words, built from the same data
        let refused = PassError {
            index: 2,
            codec: Codec::Dts,
            rate: 48000,
            why: NotPassed::DriverRefuses {
                rate: 192_000,
                channels: 8,
            },
        };
        assert_eq!(
            refused.to_string(),
            "#2 DTS at 48000 Hz: the sink's ELD allows no 192000 Hz 8 ch, so the HDMI audio driver would refuse it"
        );
        assert_eq!(tracks(&[ac3, flac], &all, Some(&tv())).len(), 2);
    }
}
