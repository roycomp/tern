// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Which audio stream of a file goes out, and as what: a pure function of the streams, the
//! settings and the sink's ELD.
//!
//! A stream is playable when its passthrough is on (the settings' Audio group, or
//! `TERN_PASSTHROUGH`), the Pi 5's HDMI takes an IEC 61937 rate for it, and the sink's ELD
//! lists it, at a rate and channel count the kernel's HDMI audio driver then opens
//! (`TERN_ELD_CHECK`); an unplayable stream is never chosen: Tern doesn't decode audio, so a
//! file with none plays its video silent, saying why. The ELD wins over the settings: a
//! format switched on for a sink whose ELD doesn't list it is not sent. Among the playable
//! ones, main tracks come before commentary, audio
//! description and tracks for the hearing or visually impaired (the file's dispositions, or a
//! title saying so), which are chosen only when nothing else is playable. Then:
//! 1. the language: earliest in `TERN_AUDIO_LANG` wins (all match when it is `any`, the
//!    default: no language is assumed);
//! 2. the format: TrueHD, DTS-HD MA, E-AC-3, DTS-HD HRA, DTS, AC-3; more channels, then
//!    Atmos, within one;
//! 3. the file's default flag (after the format, also with no language preference: a
//!    file's default is often its compatible AC-3 track, not its best one);
//! 4. the lowest index.
//!
//! With no track in a wanted language: the default-flagged one (lowest index), else the
//! first.

use std::fmt;

use crate::iec61937::{self, Codec, Eld, WireFormat};
use crate::language;
use crate::settings::Settings;
use crate::status::AudioInfo;

/// An audio stream as the file declares it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioStream {
    pub index: usize,
    /// FFmpeg's codec name ("truehd", "aac").
    pub name: String,
    /// The codec when it can go out as IEC 61937.
    pub codec: Option<Codec>,
    pub rate: u32,
    pub channels: u8,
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
        let title = self.title.to_lowercase();
        if title.contains("commentary") {
            return Some("commentary (by its title)");
        }
        if title.contains("audio description") || title.contains("descriptive") {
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

/// The audio stream to pass through and its wire format, with the status to show and the
/// reason for the log.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioChoice {
    pub stream: Option<usize>,
    pub wire: Option<WireFormat>,
    pub info: AudioInfo,
    /// Why this stream: one line for the log.
    pub reason: String,
}

/// Whether the stream can go out on this sink, and as what; `Err` says why not.
fn playable(s: &AudioStream, settings: &Settings, eld: Option<&Eld>) -> Result<WireFormat, String> {
    let Some(codec) = s.codec else {
        return Err(format!(
            "#{} {}: not a bitstream format (Tern doesn't decode audio yet)",
            s.index, s.name
        ));
    };
    if !settings.passes(setting_name(codec)) {
        let what = if settings.passthrough.is_empty() {
            "passthrough is off"
        } else {
            "its passthrough is off"
        };
        return Err(format!(
            "#{} {}: {what} (the settings, or TERN_PASSTHROUGH)",
            s.index,
            codec.name()
        ));
    }
    let Some(wire) = iec61937::wire_format(codec, s.rate) else {
        return Err(format!(
            "#{} {} at {} Hz: no IEC 61937 rate the HDMI output takes",
            s.index,
            codec.name(),
            s.rate
        ));
    };
    if settings.eld_check
        && let Some(eld) = eld
        && !eld.supports(&wire)
    {
        return Err(format!(
            "#{} {}: the sink's ELD doesn't list it",
            s.index,
            codec.name()
        ));
    }
    if settings.eld_check
        && let Some(eld) = eld
        && !eld.kernel_takes(&wire)
    {
        return Err(format!(
            "#{} {} at {} Hz: the sink's ELD allows no {} Hz {} ch, so the HDMI audio driver would refuse it",
            s.index,
            codec.name(),
            s.rate,
            wire.rate,
            wire.channels
        ));
    }
    Ok(wire)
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

/// Chooses the stream (module comment). With none playable, the file plays silent and
/// `info.note` says why.
pub fn choose_audio(
    streams: &[AudioStream],
    settings: &Settings,
    eld: Option<&Eld>,
) -> AudioChoice {
    let mut notes = Vec::new();
    let mut candidates: Vec<(&AudioStream, WireFormat)> = Vec::new();
    for s in streams {
        match playable(s, settings, eld) {
            Ok(wire) => candidates.push((s, wire)),
            Err(why) => notes.push(why),
        }
    }
    if candidates.is_empty() {
        let first = streams.first();
        return AudioChoice {
            stream: None,
            wire: None,
            info: AudioInfo {
                codec: first.map(|s| s.name.clone()).unwrap_or_default(),
                language: first.map(|s| s.language.clone()).unwrap_or_default(),
                passthrough: false,
                atmos: false,
                stream_rate: first.map_or(0, |s| s.rate),
                stream_channels: first.map_or(0, |s| s.channels),
                wire_rate: 0,
                wire_channels: 0,
                hbr: false,
                note: if streams.is_empty() {
                    "no audio stream".into()
                } else {
                    format!("no sound: {}", notes.join("; "))
                },
            },
            reason: if streams.is_empty() {
                "the file has no audio stream".into()
            } else {
                "no stream can go out on this sink".into()
            },
        };
    }

    // main tracks first; the others only when nothing else is playable
    let main: Vec<_> = candidates
        .iter()
        .filter(|(s, _)| s.special().is_none())
        .copied()
        .collect();
    let mut why = Vec::new();
    let pool = if main.is_empty() {
        why.push("only commentary or description tracks can play".to_string());
        candidates.clone()
    } else {
        let skipped: Vec<String> = candidates
            .iter()
            .filter_map(|(s, _)| s.special().map(|w| format!("#{} {w}", s.index)))
            .collect();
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
    let matching: Vec<_> = pool
        .iter()
        .filter_map(|&(s, w)| lang_rank(s).map(|r| (r, s, w)))
        .collect();
    // the best is the smallest key
    let best = matching.iter().min_by_key(|(rank, s, _)| {
        (
            *rank,
            std::cmp::Reverse(s.codec.map_or(0, format_rank)),
            std::cmp::Reverse(s.channels),
            std::cmp::Reverse(s.atmos),
            !s.default,
            s.index,
        )
    });
    let (chosen, wire) = match best {
        Some(&(rank, s, w)) => {
            let rivals = matching.iter().filter(|(r, _, _)| *r == rank).count();
            let lang = if prefs.is_empty() {
                "no language preference (TERN_AUDIO_LANG=any)".to_string()
            } else {
                format!(
                    "language {} ({} of {} wanted)",
                    prefs[rank],
                    ordinal(rank + 1),
                    prefs.len()
                )
            };
            why.insert(
                0,
                if rivals > 1 {
                    format!("{lang}; the best format of {rivals} such tracks")
                } else {
                    lang
                },
            );
            (s, w)
        }
        None => {
            let wanted = prefs.join(", ");
            // a track in the language that can't play (its passthrough off, say) is no help
            let unplayable: Vec<String> = streams
                .iter()
                .filter(|s| lang_rank(s).is_some())
                .filter(|s| !candidates.iter().any(|(c, _)| c.index == s.index))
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
            match pool
                .iter()
                .filter(|(s, _)| s.default)
                .min_by_key(|(s, _)| s.index)
            {
                Some(&(s, w)) => {
                    why.insert(0, format!("{wanted}: the file's default track"));
                    (s, w)
                }
                None => {
                    let (s, w) = pool
                        .iter()
                        .min_by_key(|(s, _)| s.index)
                        .copied()
                        .unwrap_or(candidates[0]);
                    why.insert(
                        0,
                        format!("{wanted} and none marked default: the first one"),
                    );
                    (s, w)
                }
            }
        }
    };
    let codec = chosen
        .codec
        .map_or_else(|| chosen.name.clone(), |c| c.name().to_string());
    AudioChoice {
        stream: Some(chosen.index),
        wire: Some(wire),
        info: AudioInfo {
            codec,
            language: chosen.language.clone(),
            passthrough: true,
            atmos: chosen.atmos,
            stream_rate: chosen.rate,
            stream_channels: chosen.channels,
            wire_rate: wire.rate,
            wire_channels: wire.channels,
            hbr: wire.hbr(),
            note: notes.join("; "),
        },
        reason: why.join("; "),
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
        assert!(c.info.note.contains("#3 aac: not a bitstream format"));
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
        assert!(c.info.note.contains("not a bitstream format"));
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
             #2 AC3: passthrough is off (the settings, or TERN_PASSTHROUGH)"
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
}
