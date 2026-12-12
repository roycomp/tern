// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use super::chan::*;
use super::*;
use crate::iec61937::Sad;

const FIVE_ONE_SIDE: [i32; 6] = [
    FRONT_LEFT,
    FRONT_RIGHT,
    FRONT_CENTER,
    LOW_FREQUENCY,
    SIDE_LEFT,
    SIDE_RIGHT,
];
const FIVE_ONE_BACK: [i32; 6] = [
    FRONT_LEFT,
    FRONT_RIGHT,
    FRONT_CENTER,
    LOW_FREQUENCY,
    BACK_LEFT,
    BACK_RIGHT,
];
const SEVEN_ONE: [i32; 8] = [
    FRONT_LEFT,
    FRONT_RIGHT,
    FRONT_CENTER,
    LOW_FREQUENCY,
    BACK_LEFT,
    BACK_RIGHT,
    SIDE_LEFT,
    SIDE_RIGHT,
];

/// A sink: its speaker allocation and LPCM descriptors (channels, rate mask).
fn sink(speakers: u8, lpcm: &[(u8, u8)]) -> Eld {
    Eld {
        version: 2,
        monitor_name: "Sink".into(),
        sads: lpcm
            .iter()
            .map(|&(ch, rates)| Sad {
                format_code: 1,
                max_channels: ch,
                rates,
                byte3: 0x07,
            })
            .collect(),
        speakers,
    }
}

/// A TV with stereo speakers and 2-channel LPCM up to 48 kHz.
fn stereo_tv() -> Eld {
    sink(0x01, &[(2, 0x07)])
}

/// A 5.1 receiver: FL/FR, LFE, FC, RL/RR; LPCM 6 ch up to 96 kHz, 2 ch up to 192.
fn avr_51() -> Eld {
    sink(0x0f, &[(6, 0x1f), (2, 0x7f)])
}

/// A 7.1 receiver: 8 ch LPCM 32-192 kHz.
fn avr_71() -> Eld {
    sink(0x4f, &[(8, 0x7f)])
}

fn names(order: &[Option<Speaker>]) -> String {
    PcmPlan::order_names(order)
}

#[test]
fn the_kernels_channel_allocation() {
    assert_eq!(kernel_ca(2, 0x01), Some(0x00));
    assert_eq!(kernel_ca(6, 0x0f), Some(0x0b));
    assert_eq!(kernel_ca(8, 0x4f), Some(0x13));
    // 8 channels on a 5.1 sink: CA 0x0b with two silent slots
    assert_eq!(kernel_ca(8, 0x0f), Some(0x0b));
    // a stereo sink can't take 6 channels: hw_params fails
    assert_eq!(kernel_ca(6, 0x01), None);
    assert_eq!(kernel_ca(4, 0x01), None);
    // no speaker allocation (no sink): the kernel says CA 0 for any count
    assert_eq!(kernel_ca(8, 0x00), Some(0x00));
    assert_eq!(names(&kernel_order(0x0b, 6)), "FL FR LFE FC RL RR");
    assert_eq!(names(&kernel_order(0x13, 8)), "FL FR LFE FC RL RR RLC RRC");
    assert_eq!(names(&kernel_order(0x0b, 8)), "FL FR LFE FC RL RR - -");
    assert_eq!(names(&kernel_order(0x03, 4)), "FL FR LFE FC");
    assert_eq!(names(&kernel_order(0x0f, 8)), "FL FR LFE FC RL RR RC -");
    assert_eq!(names(&kernel_order(0x07, 6)), "FL FR LFE FC RC -");
    assert_eq!(names(&kernel_order(0x1f, 8)), "FL FR LFE FC - - FLC FRC");
    assert_eq!(speakers_from_alloc(0x4f).count_ones(), 8);
}

/// Layout plans from the sink's speaker allocation: stereo only, 5.1, 7.1, and none.
#[test]
fn layouts_planned_from_the_speaker_allocation() {
    // 5.1 on a 5.1 receiver: 6 channels, the kernel's 5.1 order, no downmix
    let p = plan(&FIVE_ONE_SIDE, 48000, Some(&avr_51()));
    assert_eq!((p.channels, p.ca, p.rate), (6, 0x0b, 48000), "{p}");
    assert_eq!(names(&p.order), "FL FR LFE FC RL RR");
    assert!(p.downmix.is_empty(), "{p}");
    // 7.1 on a 7.1 receiver: 8 channels, back surrounds on RLC/RRC
    let p = plan(&SEVEN_ONE, 48000, Some(&avr_71()));
    assert_eq!((p.channels, p.ca), (8, 0x13), "{p}");
    assert!(p.downmix.is_empty());
    // 7.1 on the 5.1 receiver: 6 channels, the back surrounds folded into the surrounds
    let p = plan(&SEVEN_ONE, 48000, Some(&avr_51()));
    assert_eq!((p.channels, p.ca), (6, 0x0b), "{p}");
    assert_eq!(p.downmix, "7.1 to 5.1");
    // 5.1 on the 7.1 receiver: still 6 channels (8 would add two silent ones)
    let p = plan(&FIVE_ONE_BACK, 48000, Some(&avr_71()));
    assert_eq!((p.channels, p.ca), (6, 0x0b), "{p}");
    // 5.1 and 7.1 on a stereo TV: 2 channels, downmixed
    for (src, name) in [
        (&FIVE_ONE_SIDE[..], "5.1 to 2.0"),
        (&SEVEN_ONE[..], "7.1 to 2.0"),
    ] {
        let p = plan(src, 48000, Some(&stereo_tv()));
        assert_eq!((p.channels, p.ca), (2, 0x00), "{p}");
        assert_eq!(p.downmix, name);
    }
    // no ELD (the TV in standby): stereo, at a rate the kernel opens without one
    for eld in [None, Some(&sink(0x00, &[(8, 0x7f)]))] {
        let p = plan(&SEVEN_ONE, 96000, eld);
        assert_eq!(p.channels, 2, "{p}");
        assert_eq!(p.downmix, "7.1 to 2.0");
        if eld.is_none() {
            assert_eq!(p.rate, 48000, "resampled to what an empty ELD allows");
            assert!(p.why.contains("no ELD"), "{}", p.why);
        }
    }
    // stereo stays stereo; 3.0 takes the 4-channel allocation with a silent LFE
    let p = plan(&[FRONT_LEFT, FRONT_RIGHT], 44100, Some(&avr_71()));
    assert_eq!((p.channels, p.rate), (2, 44100));
    let p = plan(
        &[FRONT_LEFT, FRONT_RIGHT, FRONT_CENTER],
        48000,
        Some(&avr_51()),
    );
    assert_eq!((p.channels, p.ca), (4, 0x03), "{p}");
    assert!(p.downmix.is_empty());
}

#[test]
fn the_rate_is_the_streams_unless_the_sink_lacks_it() {
    // 96 kHz on the stereo TV (48 kHz at most): 48 kHz, resampled
    let p = plan(&[FRONT_LEFT, FRONT_RIGHT], 96000, Some(&stereo_tv()));
    assert_eq!(p.rate, 48000);
    assert!(p.resampled());
    // 88.2 kHz: the 44.1 kHz family's best
    let p = plan(&[FRONT_LEFT, FRONT_RIGHT], 88200, Some(&stereo_tv()));
    assert_eq!(p.rate, 44100);
    // 7.1 at 192 kHz on the 5.1 receiver: 6 channels up to 96 kHz
    let p = plan(&SEVEN_ONE, 192000, Some(&avr_51()));
    assert_eq!((p.channels, p.rate), (6, 96000), "{p}");
    // 24-bit 96 kHz 5.1 on the 7.1 receiver: as it is
    let p = plan(&FIVE_ONE_SIDE, 96000, Some(&avr_71()));
    assert_eq!((p.channels, p.rate), (6, 96000));
    assert!(!p.resampled());
    assert_eq!(
        p.to_string(),
        "LPCM 96000 Hz x 6 ch, CA 0x0b (FL FR LFE FC RL RR)"
    );
}

/// The samples are reordered to the map read back from ALSA: FFmpeg's FL FR FC LFE ... to
/// HDMI's FL FR LFE FC ..., the classic FC/LFE swap, bit for bit.
#[test]
fn channels_are_reordered_to_the_read_back_map() {
    // SND_CHMAP_ FL 3, FR 4, LFE 8, FC 7, RL 5, RR 6: CA 0x0b as the kernel reports it
    let order = order_from_alsa(&[3, 4, 8, 7, 5, 6]);
    assert_eq!(names(&order), "FL FR LFE FC RL RR");
    let m = matrix(&FIVE_ONE_SIDE, &order);
    assert!(m.is_reorder() && !m.downmix && m.scale == 1.0, "{m:?}");
    // one distinct value per source channel: each lands on its speaker
    let out = m.apply(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    assert_eq!(out, vec![1.0, 2.0, 4.0, 3.0, 5.0, 6.0]);
    // 5.1(back) puts its back pair on RL/RR too
    let out = matrix(&FIVE_ONE_BACK, &order).apply(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    assert_eq!(out, vec![1.0, 2.0, 4.0, 3.0, 5.0, 6.0]);
    // 7.1: sides to RL/RR, backs to RLC/RRC
    let order71 = order_from_alsa(&[3, 4, 8, 7, 5, 6, 14, 15]);
    let out = matrix(&SEVEN_ONE, &order71).apply(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]);
    assert_eq!(out, vec![1.0, 2.0, 4.0, 3.0, 7.0, 8.0, 5.0, 6.0]);
    // a map that differs from the model (another driver's order) is followed as read
    let odd = order_from_alsa(&[3, 4, 7, 8, 5, 6]);
    let out = matrix(&FIVE_ONE_SIDE, &odd).apply(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    assert_eq!(out, vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    // unknown and N/A positions stay silent
    let padded = order_from_alsa(&[3, 4, 8, 7, 5, 6, 0, 1]);
    let out = matrix(&FIVE_ONE_SIDE, &padded).apply(&[1.0; 6]);
    assert_eq!(&out[6..], &[0.0, 0.0]);
}

/// Downmix levels: centre and surrounds at -3 dB, LFE dropped, scaled so nothing clips.
#[test]
fn downmix_levels_and_no_clipping() {
    let stereo = kernel_order(0x00, 2);
    let m = matrix(&FIVE_ONE_SIDE, &stereo);
    assert!(m.downmix && !m.is_reorder());
    let k = 1.0 / (1.0 + 2.0 * HALF_POWER);
    assert!((m.scale - k).abs() < 1e-12, "{}", m.scale);
    let row_l = [1.0, 0.0, HALF_POWER, 0.0, HALF_POWER, 0.0].map(|g| g * k);
    for (c, want) in row_l.iter().enumerate() {
        assert!(
            (m.gain(0, c) - want).abs() < 1e-12,
            "L from {c}: {}",
            m.gain(0, c)
        );
    }
    assert_eq!(m.gain(0, 3), 0.0, "LFE dropped");
    assert_eq!(m.gain(1, 0), 0.0, "nothing of L in R");
    // full scale in every channel at once still fits
    for input in [[1.0; 6], [-1.0; 6]] {
        assert!(m.apply(&input).iter().all(|v| v.abs() <= 1.0 + 1e-12));
    }
    // 7.1 to 5.1: the back surrounds into the surrounds at -3 dB
    let m = matrix(&SEVEN_ONE, &kernel_order(0x0b, 6));
    let k = 1.0 / (1.0 + HALF_POWER);
    assert!((m.scale - k).abs() < 1e-12);
    // RL (row 4) takes SL (col 6) at unity and BL (col 4) at -3 dB, before scaling
    assert!((m.gain(4, 6) - k).abs() < 1e-12);
    assert!((m.gain(4, 4) - HALF_POWER * k).abs() < 1e-12);
    assert!(
        (m.gain(2, 3) - k).abs() < 1e-12,
        "LFE kept on a sink with one"
    );
    assert!(m.apply(&[1.0; 8]).iter().all(|v| *v <= 1.0 + 1e-12));
    // 7.1 to 2.0: backs reach the fronts through the surrounds (-6 dB)
    let m = matrix(&SEVEN_ONE, &stereo);
    let k = m.scale;
    assert!((m.gain(0, 4) - 0.5 * k).abs() < 1e-12);
    assert!(m.apply(&[1.0; 8]).iter().all(|v| *v <= 1.0 + 1e-12));
}

#[test]
fn mono_goes_to_both_fronts_and_layouts_have_defaults() {
    let p = plan(&[FRONT_CENTER], 48000, Some(&avr_51()));
    assert_eq!(p.channels, 2);
    assert!(p.downmix.is_empty(), "mono isn't a downmix");
    let out = p.matrix().apply(&[1.0]);
    assert!((out[0] - HALF_POWER).abs() < 1e-12 && (out[1] - HALF_POWER).abs() < 1e-12);
    // the stream's mask when it matches its count, else FFmpeg's default for the count
    assert_eq!(source_layout(0x60f, 6), FIVE_ONE_SIDE.to_vec());
    assert_eq!(source_layout(0, 6), FIVE_ONE_BACK.to_vec());
    assert_eq!(
        source_layout(0x3f, 8),
        SEVEN_ONE.to_vec(),
        "a mask of 6 bits for 8"
    );
    assert_eq!(source_name(&SEVEN_ONE), "7.1");
    assert_eq!(source_name(&[FRONT_LEFT, FRONT_RIGHT]), "2.0");
}

#[test]
fn pcm_channel_status_is_linear_audio() {
    let p = plan(&FIVE_ONE_SIDE, 48000, Some(&avr_51()));
    assert_eq!(p.channel_status(), [0x04, 0x82, 0x00, 0x02]);
    assert_eq!(
        p.alsa_device("hdmi:CARD=vc4hdmi0,DEV=0"),
        "hdmi:CARD=vc4hdmi0,DEV=0,AES0=0x04,AES1=0x82,AES2=0x00,AES3=0x02"
    );
    let p = plan(&[FRONT_LEFT, FRONT_RIGHT], 44100, Some(&avr_51()));
    assert_eq!(p.channel_status()[3], 0x00);
    let p = plan(&FIVE_ONE_SIDE, 96000, Some(&avr_71()));
    assert_eq!(p.channel_status()[3], 0x0a);
}

#[test]
fn ac3_decoders_open_without_dynamic_range_compression() {
    assert_eq!(decoder_options("ac3", false), [("drc_scale", "0")]);
    assert_eq!(decoder_options("eac3", false), [("drc_scale", "0")]);
    assert!(
        decoder_options("eac3", true).is_empty(),
        "FFmpeg's default DRC"
    );
    for other in ["truehd", "dts", "aac", "opus", "flac"] {
        assert!(decoder_options(other, false).is_empty(), "{other}");
    }
}

#[test]
fn the_read_back_map_wins_when_usable() {
    let p = plan(&FIVE_ONE_SIDE, 48000, Some(&avr_51()));
    let (order, why) = routing(&p, Some(&[3, 4, 8, 7, 5, 6]));
    assert_eq!(order, p.order);
    assert!(why.contains("as planned"), "{why}");
    let (order, why) = routing(&p, Some(&[3, 4, 7, 8, 5, 6]));
    assert_eq!(names(&order), "FL FR FC LFE RL RR");
    assert!(why.contains("following ALSA's"), "{why}");
    // all unknown (no allocation chosen), too short, or none: the plan
    for map in [Some(&[0u32; 6][..]), Some(&[3, 4][..]), None] {
        assert_eq!(routing(&p, map).0, p.order, "{map:?}");
    }
    let s = p.stereo_fallback();
    assert_eq!((s.channels, s.ca, s.rate), (2, 0, 48000));
    assert_eq!(s.downmix, "5.1 to 2.0");
}

#[test]
fn frame_kinds_a_resampler_takes_or_refuses() {
    let kind = |channels: i32, format, rate| FrameKind {
        channels,
        layout: source_layout(0, channels.clamp(0, 16) as u8),
        format,
        rate,
    };
    let fltp51 = kind(6, 8, 48000);
    assert_eq!(fltp51.refusal(), None);
    assert_eq!(fltp51.mismatch(&fltp51.clone()), None);
    // another format, rate, channel count or layout: refused by the resampler built for it
    for other in [kind(6, 1, 48000), kind(6, 8, 44100), kind(2, 8, 48000)] {
        let why = fltp51.mismatch(&other).expect("a mismatch");
        assert!(why.starts_with("a frame of "), "{why}");
    }
    let side = FrameKind {
        layout: FIVE_ONE_SIDE.to_vec(),
        ..fltp51.clone()
    };
    let back = FrameKind {
        layout: FIVE_ONE_BACK.to_vec(),
        ..fltp51.clone()
    };
    assert!(side.mismatch(&back).is_some());
    // what no resampler is built for
    let many = FrameKind {
        channels: 24,
        layout: (0..16).collect(),
        format: 8,
        rate: 48000,
    };
    assert_eq!(many.refusal().as_deref(), Some("24 channels, more than 16"));
    assert!(kind(0, 8, 48000).refusal().is_some());
    assert!(kind(2, 8, 0).refusal().is_some());
    let short = FrameKind {
        layout: vec![FRONT_LEFT],
        ..kind(2, 8, 48000)
    };
    assert!(short.refusal().is_some());
}

#[test]
fn priming_silence_from_the_first_packet_that_decodes() {
    assert_eq!(priming_frames(0, 21_333, 48000), 1023);
    assert_eq!(priming_frames(1_000, 1_000, 48000), 0, "on time");
    assert_eq!(priming_frames(50_000, 0, 48000), 0, "early");
    assert_eq!(
        priming_frames(0, 1_000_001, 48000),
        0,
        "over a second: not priming"
    );
    assert_eq!(priming_frames(0, 1_000_000, 48000), 48000);
    // AAC: the first packet gives no frame, the next frame is 2112 samples late
    let mut p = Priming::default();
    p.packet(Some(-44_000));
    p.packet_done(true);
    p.packet(Some(-22_667));
    p.packet_done(true);
    assert_eq!(p.frame(Some(0), 48000), 2112);
    assert_eq!(p.frame(Some(21_333), 48000), 0, "only the first frame");
    // a first packet that fails doesn't count: the player times from the next one
    let mut p = Priming::default();
    p.packet(Some(0));
    p.packet_done(false);
    p.packet(Some(32_000));
    p.packet_done(true);
    assert_eq!(p.frame(Some(32_000), 48000), 0, "not a packet late");
    // a later failure keeps the first
    let mut p = Priming::default();
    p.packet(Some(0));
    p.packet_done(true);
    p.packet(Some(32_000));
    p.packet_done(false);
    assert_eq!(p.frame(Some(64_000), 48000), 3072);
    // a reset (a seek) starts over
    p.reset();
    p.packet(Some(5_000_000));
    p.packet_done(true);
    assert_eq!(p.frame(Some(5_010_000), 48000), 480);
    // no time on either side: none
    let mut p = Priming::default();
    p.packet(None);
    p.packet_done(true);
    assert_eq!(p.frame(Some(10_000), 48000), 0);
}

#[test]
fn a_refused_layout_is_retried_as_stereo_once() {
    let p = plan(&FIVE_ONE_SIDE, 48000, Some(&avr_51()));
    assert_eq!(p.channels, 6);
    let s = retry_plan(&p).expect("stereo");
    assert_eq!((s.channels, s.ca, s.rate), (2, 0, 48000));
    assert_eq!(s.downmix, "5.1 to 2.0");
    assert_eq!(names(&s.order), "FL FR");
    assert!(retry_plan(&s).is_none(), "stereo is not retried");
    // above 48 kHz the retry takes the family's base rate, which every sink has
    let p = plan(&FIVE_ONE_SIDE, 96000, Some(&avr_51()));
    assert_eq!(retry_plan(&p).map(|s| s.rate), Some(48000));
    let p = plan(&FIVE_ONE_SIDE, 88200, Some(&avr_51()));
    assert!(retry_plan(&p).is_some_and(|s| s.rate == 44100 || s.rate == 48000));
}

#[test]
fn matrices_describe_themselves() {
    let five_one = plan(&FIVE_ONE_SIDE, 48000, Some(&avr_51()));
    let m = matrix(&FIVE_ONE_SIDE, &five_one.order);
    assert_eq!(
        m.describe(&FIVE_ONE_SIDE),
        "channels moved, samples unchanged"
    );
    let stereo = kernel_order(0, 2);
    let m = matrix(&FIVE_ONE_SIDE, &stereo);
    assert_eq!(
        m.describe(&FIVE_ONE_SIDE),
        "downmixed, scaled -7.7 dB so nothing clips"
    );
    let mono = [FRONT_CENTER];
    assert_eq!(
        matrix(&mono, &stereo).describe(&mono),
        "mono to both fronts at -3 dB"
    );
}
