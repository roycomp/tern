// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use super::*;
use tern_api::fake::FakeSessions;
use tern_api::playback::fake::{sample_audio, sample_decoding, sample_media, sample_output};
use tern_api::playback::status::{Chapter, Monotonic, SoftwareDecoding};
use tern_api::playback::tracks::{
    Downmix, ForcedTrack, Layout, OutputFailure, SubtitleFailure, TrackFlags,
};

fn r(num: u64, den: u64) -> Option<Rational> {
    Rational::new(num, den)
}

const FILM: &str = "Film 2160p.mkv";
const CLIP: &str = "clip.mkv";

/// A track of `codec`, `bitstream`, playable as `playable`.
fn track(id: u32, codec: &str, bitstream: Option<Bitstream>, playable: Playable) -> AudioTrack {
    AudioTrack {
        id: TrackId(id),
        codec: codec.into(),
        bitstream,
        atmos: false,
        channels: 6,
        layout: Some(Layout { main: 5, lfe: 1 }),
        rate: Some(48000),
        language: "eng".into(),
        language_code: Some("eng".into()),
        title: String::new(),
        flags: TrackFlags::default(),
        playable,
    }
}

fn media_with(audio: Vec<AudioTrack>) -> Media {
    Media {
        audio,
        ..sample_media(CLIP)
    }
}

fn plays(id: u32, delivery: Delivery, chosen_by: ChosenBy) -> AudioState {
    AudioState {
        track: Some(TrackId(id)),
        delivery: Some(delivery),
        failed: None,
        chosen_by,
    }
}

#[test]
fn times() {
    assert_eq!(time(Duration::from_secs(0)), "0:00");
    assert_eq!(time(Duration::from_secs(83)), "1:23");
    assert_eq!(time(Duration::from_secs(3723)), "1:02:03");
    assert_eq!(time(Duration::from_millis(59_999)), "0:59");
}

#[test]
fn rates() {
    assert_eq!(frame_rate(r(24000, 1001)), "23.976");
    assert_eq!(frame_rate(r(30000, 1001)), "29.97");
    assert_eq!(frame_rate(r(60000, 1001)), "59.94");
    assert_eq!(frame_rate(r(25, 1)), "25");
    assert_eq!(frame_rate(r(50000, 1000)), "50");
    assert_eq!(frame_rate(r(0, 0)), "?");
    assert_eq!(refresh(r(24000, 1001)), "23.976 Hz");
    assert_eq!(refresh(r(60, 1)), "60.000 Hz");
    assert_eq!(refresh(r(60000, 1001)), "59.940 Hz");
    // a mode's own: its pixel clock over its pixels
    assert_eq!(refresh(r(297_000_000, 5500 * 2250)), "24.000 Hz");
    assert_eq!(refresh(None), "0.000 Hz");
    // the largest parts a rational holds are worded, not overflowed
    assert_eq!(refresh(r(u64::MAX, u64::MAX)), "1.000 Hz");
    assert_eq!(frame_rate(r(u64::MAX, 1)), u64::MAX.to_string());
    assert_eq!(sample_rate(48000), "48 kHz");
    assert_eq!(sample_rate(44100), "44.1 kHz");
    assert_eq!(sample_rate(192000), "192 kHz");
}

#[test]
fn lines_for_an_hdr10_truehd_film() {
    let m = sample_media(FILM);
    assert_eq!(
        video(Some(&m), Some(&sample_decoding(FILM))),
        "HEVC 3840×2160 · 23.976 fps · 10-bit · HDR10 · hardware"
    );
    // a software decoder as the player names it
    let sw = Decoding::Software(SoftwareDecoding {
        decoder: "h264".into(),
        threads: 4,
        threading: Threading::Unknown,
        conversion: None,
        deinterlacing: true,
    });
    let line = video(Some(&sample_media(CLIP)), Some(&sw));
    assert!(
        line.ends_with("· software h264, 4 threads, bwdif"),
        "{line}"
    );
    assert_eq!(
        decoder(&sample_decoding(CLIP)),
        "software h264, 4 frame threads"
    );
    let o = Output {
        encoding: Some(PixelEncoding::Ycbcr422),
        ..sample_output(FILM)
    };
    assert_eq!(
        display(Some(&o)),
        "3840×2160 @ 23.976 Hz (exact) · HDR10 · 12 bpc · BT2020_RGB · YCbCr 4:2:2"
    );
    assert_eq!(
        audio(Some(&m), Some(&sample_audio(FILM))),
        "TrueHD Atmos · eng · 48 kHz 8 ch · passthrough, HDMI 192 kHz 8 ch HBR"
    );
    // decoded: why not passed through
    let eac3 = media_with(vec![track(
        1,
        "eac3",
        Some(Bitstream::Eac3),
        Playable::Decoded {
            not_passed: Some(PassRefusal {
                why: NotPassed::NotListed,
                core: None,
            }),
        },
    )]);
    let pcm = |channels, downmix| Delivery::Decoded {
        rate: 48000,
        channels,
        downmix,
    };
    assert_eq!(
        audio(Some(&eac3), Some(&plays(1, pcm(6, None), ChosenBy::Core))),
        "E-AC-3 · eng · 48 kHz 6 ch · decoded, PCM 48 kHz 6 ch (the sink's ELD doesn't list it)"
    );
    let aac = media_with(vec![track(
        1,
        "aac",
        None,
        Playable::Decoded { not_passed: None },
    )]);
    let stereo = Downmix {
        from: Layout { main: 5, lfe: 1 },
        to: Layout { main: 2, lfe: 0 },
    };
    assert_eq!(
        audio(
            Some(&aac),
            Some(&plays(1, pcm(2, Some(stereo)), ChosenBy::Core))
        ),
        "AAC · eng · 48 kHz 6 ch · decoded, PCM 48 kHz 2 ch, downmix 5.1 to 2.0"
    );
    // nothing on the wire: no track could go out, or the output failed
    let dts = media_with(vec![track(
        1,
        "dts",
        None,
        Playable::No {
            not_passed: None,
            not_decoded: NotDecoded::NoDecoder,
        },
    )]);
    let none = AudioState {
        track: None,
        delivery: None,
        failed: None,
        chosen_by: ChosenBy::Core,
    };
    assert_eq!(
        audio(Some(&dts), Some(&none)),
        "DTS · eng · 48 kHz 6 ch · no sound: #1 dts: FFmpeg has no decoder for it"
    );
    let failed = AudioState {
        failed: Some(OutputFailure { errno: None }),
        ..sample_audio(FILM)
    };
    assert_eq!(
        audio(Some(&m), Some(&failed)),
        "TrueHD Atmos · eng · 48 kHz 8 ch · no sound: the audio output failed"
    );
    let c = Counters {
        shown: 1234,
        dropped: 3,
        repeated: 1,
        late: 2,
        dropped_in_jumps: 2,
        ..Default::default()
    };
    assert_eq!(
        counters(&c, 2400),
        "shown 1234 · dropped 3 (2 in jumps) · repeated 1 · late 2 · corrupt 0 · underruns 0 · A/V +2.4 ms"
    );
    assert_eq!(av_offset(-850), "-0.9 ms");
    assert_eq!(av_offset(0), "+0.0 ms");
}

#[test]
fn missing_parts() {
    assert_eq!(video(None, None), "—");
    assert_eq!(display(None), "not set yet");
    assert_eq!(audio(None, None), "—");
    // the decoder not open yet
    assert_eq!(
        video(Some(&sample_media(FILM)), None),
        "HEVC 3840×2160 · 23.976 fps · 10-bit · HDR10"
    );
    let o = Output {
        max_bpc: None,
        colorimetry: None,
        encoding: None,
        ..sample_output(CLIP)
    };
    assert_eq!(display(Some(&o)), "1920×1080 @ 23.976 Hz (exact) · SDR");
    let empty = Media {
        audio: Vec::new(),
        ..sample_media(CLIP)
    };
    let none = AudioState {
        track: None,
        delivery: None,
        failed: None,
        chosen_by: ChosenBy::Core,
    };
    assert_eq!(
        audio(Some(&empty), Some(&none)),
        "? · 0 kHz 0 ch · no audio stream"
    );
    assert_eq!(state(PlayState::Opening), "Opening…");
}

/// The audio's note says why as the core's journal does, word for word: a DTS-HD track as its
/// core, and (as the core chose at the start) the tracks that can't play; a track chosen by a
/// request says only its own.
#[test]
fn the_audio_note_says_why_as_the_journal_does() {
    let ma = AudioTrack {
        channels: 8,
        ..track(
            1,
            "dts",
            Some(Bitstream::DtsHdMa),
            Playable::Passthrough {
                format: Bitstream::Dts,
                not_whole: Some(NotPassed::FormatOff),
            },
        )
    };
    let truehd = track(
        2,
        "truehd",
        Some(Bitstream::TrueHd),
        Playable::No {
            not_passed: Some(PassRefusal {
                why: NotPassed::DriverRefuses {
                    rate: 192_000,
                    channels: 8,
                },
                core: None,
            }),
            not_decoded: NotDecoded::NoDecoder,
        },
    );
    let hra = track(
        3,
        "dts",
        Some(Bitstream::DtsHdHra),
        Playable::No {
            not_passed: Some(PassRefusal {
                why: NotPassed::AllOff,
                core: Some(NotPassed::AllOff),
            }),
            not_decoded: NotDecoded::TooManyChannels { max: 16 },
        },
    );
    let m = media_with(vec![ma, truehd, hra]);
    let core = Delivery::Passthrough {
        format: Bitstream::Dts,
        rate: 48000,
        channels: 2,
        hbr: false,
    };
    assert_eq!(
        audio(Some(&m), Some(&plays(1, core, ChosenBy::Core))),
        "DTS · eng · 48 kHz 8 ch · passthrough, HDMI 48 kHz 2 ch (as its DTS core: its \
         passthrough is off (the settings, or TERN_PASSTHROUGH); #2 TrueHD at 48000 Hz: the \
         sink's ELD allows no 192000 Hz 8 ch, so the HDMI audio driver would refuse it; FFmpeg \
         has no decoder for it; #3 DTS-HD HRA: passthrough is off (the settings, or \
         TERN_PASSTHROUGH); as its DTS core: passthrough is off (the settings, or \
         TERN_PASSTHROUGH); 6 channels, more than Tern decodes (16))"
    );
    assert_eq!(
        audio(Some(&m), Some(&plays(1, core, ChosenBy::Request))),
        "DTS · eng · 48 kHz 8 ch · passthrough, HDMI 48 kHz 2 ch (as its DTS core: its \
         passthrough is off (the settings, or TERN_PASSTHROUGH))"
    );
    // a DTS-HD track decoded: why neither it nor its core goes out
    let decoded = media_with(vec![track(
        1,
        "dts",
        Some(Bitstream::DtsHdMa),
        Playable::Decoded {
            not_passed: Some(PassRefusal {
                why: NotPassed::NotListed,
                core: Some(NotPassed::NoLinkRate),
            }),
        },
    )]);
    let pcm = Delivery::Decoded {
        rate: 48000,
        channels: 6,
        downmix: None,
    };
    assert_eq!(
        audio(Some(&decoded), Some(&plays(1, pcm, ChosenBy::Core))),
        "DTS-HD MA · eng · 48 kHz 6 ch · decoded, PCM 48 kHz 6 ch (the sink's ELD doesn't list \
         it; as its DTS core: no IEC 61937 rate the HDMI output takes)"
    );
}

#[test]
fn subtitles_and_chapters_are_worded_from_the_tracks() {
    let m = sample_media(CLIP);
    let state = |selection, failed| SubtitleState {
        selection,
        failed,
        chosen_by: ChosenBy::Core,
    };
    let line = |s| subtitles(Some(&m), Some(&s));
    assert_eq!(
        line(state(SubtitleSelection::Off, None)).as_deref(),
        Some("Off")
    );
    assert_eq!(
        line(state(SubtitleSelection::Forced(None), None)).as_deref(),
        Some("Forced only: none")
    );
    let forced = ForcedTrack {
        track: TrackId(5),
        pictures_only: false,
    };
    assert_eq!(
        line(state(SubtitleSelection::Forced(Some(forced)), None)).as_deref(),
        Some("Forced only: #5 eng PGS forced")
    );
    assert_eq!(
        line(state(
            SubtitleSelection::Track(TrackId(4)),
            Some(SubtitleFailure::Change)
        ))
        .as_deref(),
        Some("#4 eng SRT (can't be shown)")
    );
    assert_eq!(
        line(state(
            SubtitleSelection::Forced(Some(forced)),
            Some(SubtitleFailure::Opening)
        ))
        .as_deref(),
        Some("Forced only: #5 eng PGS forced (can't be decoded)")
    );
    let titled = SubtitleTrack {
        language: String::new(),
        title: "Signs \"and\" songs".into(),
        origin: SubtitleOrigin::Beside,
        flags: TrackFlags {
            default: true,
            hearing_impaired: true,
            ..TrackFlags::default()
        },
        ..m.subtitles[0].clone()
    };
    assert_eq!(
        subtitle_track(&titled),
        "#4 (no language) SRT default SDH external, \"Signs \\\"and\\\" songs\""
    );
    // no subtitle tracks: no line
    let film = sample_media(FILM);
    assert_eq!(
        subtitles(Some(&film), Some(&state(SubtitleSelection::Off, None))),
        None
    );

    // chapters: where the progress is, generic titles left out
    let mut f = FakeSessions::new();
    f.request(&tern_api::playback::PlaybackRequest::Open {
        session: tern_api::playback::SessionId(1),
        path: FILM.into(),
    });
    f.advance(tern_api::fake::OPEN_TIME);
    f.advance(Duration::from_secs(3700));
    let p = f.progress();
    assert_eq!(
        chapter(Some(&film), p.as_ref()).as_deref(),
        Some("Chapter 7/13 · The Long Night")
    );
    let mut c = Media {
        chapters: ["Part 1", "Chapter 02", "  "]
            .iter()
            .enumerate()
            .map(|(i, t)| Chapter {
                start: Duration::from_secs(i as u64 * 300),
                title: (*t).to_string(),
            })
            .collect(),
        ..film
    };
    let at = |chapter| Progress {
        chapter: Some(chapter),
        ..p.unwrap_or(Progress {
            state: PlayState::Playing,
            position: Duration::ZERO,
            at: Monotonic::default(),
            advancing: true,
            chapter: None,
            counters: Counters::default(),
            av_offset_micros: 0,
        })
    };
    assert_eq!(
        chapter(Some(&c), Some(&at(0))).as_deref(),
        Some("Chapter 1/3 · Part 1")
    );
    assert_eq!(
        chapter(Some(&c), Some(&at(1))).as_deref(),
        Some("Chapter 2/3")
    );
    assert_eq!(
        chapter(Some(&c), Some(&at(2))).as_deref(),
        Some("Chapter 3/3")
    );
    c.chapters[1].title = "Chapter Two".into();
    assert_eq!(
        chapter(Some(&c), Some(&at(1))).as_deref(),
        Some("Chapter 2/3 · Chapter Two")
    );
    assert_eq!(chapter(Some(&c), Some(&at(7))), None);
}

#[test]
fn every_mode_match_and_encoding_has_words() {
    let m = |rate, size, adjusting| {
        mode_match(ModeMatch {
            rate,
            size,
            adjusting,
        })
    };
    assert_eq!(m(RateMatch::Exact, SizeMatch::Ui, true), "exact");
    assert_eq!(m(RateMatch::Multiple(2), SizeMatch::Ui, true), "2x");
    assert_eq!(m(RateMatch::None, SizeMatch::Ui, true), "no match");
    assert_eq!(m(RateMatch::Exact, SizeMatch::Ui, false), "off");
    assert_eq!(m(RateMatch::None, SizeMatch::Ui, false), "off");
    assert_eq!(
        m(RateMatch::Exact, SizeMatch::Other, true),
        "exact, other size"
    );
    assert_eq!(
        m(RateMatch::Multiple(2), SizeMatch::Other, false),
        "2x, other size"
    );
    assert_eq!(
        m(RateMatch::Exact, SizeMatch::Content, true),
        "exact, content size"
    );
    assert_eq!(
        m(RateMatch::Multiple(5), SizeMatch::Content, true),
        "5x, content size"
    );
    assert_eq!(
        m(RateMatch::None, SizeMatch::Content, false),
        "content size, refresh rate kept"
    );
    assert_eq!(encoding(PixelEncoding::Ycbcr420), "YCbCr 4:2:0");
}
