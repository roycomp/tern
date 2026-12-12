// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The player's choices for a file, as plain functions: which audio stream goes out and how,
//! and whether the output goes HDR.

use tern_core::edid::Edid;
use tern_core::iec61937::{self, Codec, Eld, WireFormat};
use tern_core::settings::{HdrPolicy, Settings};
use tern_core::status::{AudioInfo, Dynamic};

use crate::backend::AudioStream;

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

/// The audio stream to pass through and its wire format, with the status to show.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioChoice {
    pub stream: Option<usize>,
    pub wire: Option<WireFormat>,
    pub info: AudioInfo,
}

/// The first stream (best first) whose codec passthrough is on, whose rate the Pi 5's HDMI
/// takes, and which the sink lists in its ELD (when `TERN_ELD_CHECK` is on and an ELD was
/// read). With none, the file plays silent and `info.note` says why.
pub fn choose_audio(
    streams: &[AudioStream],
    settings: &Settings,
    eld: Option<&Eld>,
) -> AudioChoice {
    let mut notes = Vec::new();
    for s in streams {
        let Some(codec) = s.codec else {
            notes.push(format!("#{} {}: not a bitstream format", s.index, s.name));
            continue;
        };
        if !settings.passes(setting_name(codec)) {
            notes.push(format!(
                "#{} {}: not in TERN_PASSTHROUGH",
                s.index,
                codec.name()
            ));
            continue;
        }
        let Some(wire) = iec61937::wire_format(codec, s.rate) else {
            notes.push(format!(
                "#{} {} at {} Hz: no IEC 61937 rate the HDMI output takes",
                s.index,
                codec.name(),
                s.rate
            ));
            continue;
        };
        if settings.eld_check
            && let Some(eld) = eld
            && !eld.supports(&wire)
        {
            notes.push(format!(
                "#{} {}: the sink's ELD doesn't list it",
                s.index,
                codec.name()
            ));
            continue;
        }
        return AudioChoice {
            stream: Some(s.index),
            wire: Some(wire),
            info: AudioInfo {
                codec: codec.name().to_string(),
                passthrough: true,
                atmos: s.atmos,
                stream_rate: s.rate,
                stream_channels: s.channels,
                wire_rate: wire.rate,
                wire_channels: wire.channels,
                hbr: wire.hbr(),
                note: notes.join("; "),
            },
        };
    }
    let first = streams.first();
    AudioChoice {
        stream: None,
        wire: None,
        info: AudioInfo {
            codec: first.map(|s| s.name.clone()).unwrap_or_default(),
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
                format!("silent: {}", notes.join("; "))
            },
        },
    }
}

/// The output's dynamic range for a stream's, and why when it differs.
pub fn output_dynamic(
    stream: Dynamic,
    policy: HdrPolicy,
    has_property: bool,
    edid: Option<&Edid>,
) -> (Dynamic, Option<String>) {
    if stream == Dynamic::Sdr {
        return (Dynamic::Sdr, None);
    }
    match policy {
        HdrPolicy::Off => return (Dynamic::Sdr, Some("TERN_HDR=off".into())),
        HdrPolicy::Force if has_property => return (stream, None),
        _ => {}
    }
    if !has_property {
        return (
            Dynamic::Sdr,
            Some("the connector has no HDR_OUTPUT_METADATA property".into()),
        );
    }
    let Some(edid) = edid else {
        return (
            stream,
            Some("no EDID to check the TV's HDR support against; sending HDR".into()),
        );
    };
    match (&edid.hdr, stream) {
        (None, _) => (
            Dynamic::Sdr,
            Some(
                "the TV's EDID has no HDR static metadata block (TERN_HDR=force overrides)".into(),
            ),
        ),
        (Some(h), Dynamic::Hdr10) if !h.pq => (
            Dynamic::Sdr,
            Some("the TV doesn't list SMPTE ST 2084 (PQ)".into()),
        ),
        (Some(h), Dynamic::Hlg) if !h.hlg => (Dynamic::Sdr, Some("the TV doesn't list HLG".into())),
        _ => (stream, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tern_core::edid::SinkHdr;
    use tern_core::iec61937::Sad;

    fn stream(
        index: usize,
        name: &str,
        codec: Option<Codec>,
        rate: u32,
        channels: u8,
    ) -> AudioStream {
        AudioStream {
            index,
            name: name.into(),
            codec,
            rate,
            channels,
            atmos: false,
            default: index == 1,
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

    #[test]
    fn the_best_stream_the_sink_takes_goes_out() {
        let s = Settings::default();
        let streams = [
            stream(1, "truehd", Some(Codec::TrueHd), 48000, 8),
            stream(2, "ac3", Some(Codec::Ac3), 48000, 6),
        ];
        let c = choose_audio(&streams, &s, Some(&eld(&[(12, 8), (2, 6)])));
        assert_eq!(c.stream, Some(1));
        let w = c.wire.unwrap_or_else(|| panic!("a wire format"));
        assert_eq!((w.rate, w.channels, w.aes3), (192000, 8, 0x09));
        assert!(c.info.hbr && c.info.passthrough);

        // a sink without MAT: the AC3 track instead, and the log says why
        let c = choose_audio(&streams, &s, Some(&eld(&[(2, 6)])));
        assert_eq!(c.stream, Some(2));
        assert!(c.info.note.contains("ELD"));
        assert_eq!(c.wire.map(|w| (w.rate, w.channels)), Some((48000, 2)));
    }

    #[test]
    fn eac3_goes_out_at_four_times_its_rate() {
        let c = choose_audio(
            &[stream(1, "eac3", Some(Codec::Eac3), 48000, 6)],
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
                stream(1, "aac", None, 48000, 2),
                stream(2, "dts", Some(Codec::Dts), 48000, 6),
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

    #[test]
    fn the_eld_check_can_be_turned_off() {
        let s = Settings {
            eld_check: false,
            ..Settings::default()
        };
        let c = choose_audio(
            &[stream(1, "truehd", Some(Codec::TrueHd), 48000, 8)],
            &s,
            Some(&eld(&[(2, 6)])),
        );
        assert_eq!(c.stream, Some(1));
    }

    fn edid_with(hdr: Option<SinkHdr>) -> Edid {
        Edid {
            manufacturer: "TST".into(),
            monitor_name: None,
            hdr,
            deep_color_30: true,
            deep_color_36: true,
            ycbcr444: true,
            ycbcr422: true,
            sads: Vec::new(),
            physical_address: None,
        }
    }

    #[test]
    fn hdr_goes_out_only_where_the_tv_takes_it() {
        let pq_tv = edid_with(Some(SinkHdr {
            sdr: true,
            pq: true,
            ..SinkHdr::default()
        }));
        let sdr_tv = edid_with(None);
        assert_eq!(
            output_dynamic(Dynamic::Hdr10, HdrPolicy::Auto, true, Some(&pq_tv)),
            (Dynamic::Hdr10, None)
        );
        assert_eq!(
            output_dynamic(Dynamic::Hlg, HdrPolicy::Auto, true, Some(&pq_tv)).0,
            Dynamic::Sdr
        );
        assert_eq!(
            output_dynamic(Dynamic::Hdr10, HdrPolicy::Auto, true, Some(&sdr_tv)).0,
            Dynamic::Sdr
        );
        assert_eq!(
            output_dynamic(Dynamic::Hdr10, HdrPolicy::Force, true, Some(&sdr_tv)).0,
            Dynamic::Hdr10
        );
        assert_eq!(
            output_dynamic(Dynamic::Hdr10, HdrPolicy::Off, true, Some(&pq_tv)).0,
            Dynamic::Sdr
        );
        assert_eq!(
            output_dynamic(Dynamic::Hdr10, HdrPolicy::Force, false, None).0,
            Dynamic::Sdr
        );
        assert_eq!(
            output_dynamic(Dynamic::Sdr, HdrPolicy::Force, true, None),
            (Dynamic::Sdr, None)
        );
    }
}
