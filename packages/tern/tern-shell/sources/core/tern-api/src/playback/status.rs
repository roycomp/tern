// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What a session's file is and how it plays, as data (ADR-0011's step 9): everything a player
//! screen shows, typed, for a UI to word, lay out or leave out.
//!
//! Two kinds, by how often they change:
//! - **Told on change**, as the session's events: what the file is ([`Media`]: its length,
//!   video stream, chapters and tracks; once, after `Opening` and before `Started`), how its
//!   video is decoded ([`Decoding`]), the display as set for it ([`Output`]: the mode, how it
//!   matches the video, HDR), which audio track plays and how ([`super::tracks::AudioState`]),
//!   what subtitles show ([`super::tracks::SubtitleState`]). A UI keeps the last of each; the
//!   core tells each when it first knows it, again whenever it changes, and the track states
//!   also as the answer to every track request.
//! - **Asked for**: the position, the counters and the A/V offset change with every frame, so
//!   the core doesn't send them; a UI asks ([`super::PlaybackRequest::Progress`]) when it
//!   wants them and is answered at once ([`Progress`]). The position comes with the time it
//!   was taken ([`Progress::at`], on `CLOCK_MONOTONIC`) and whether it was moving then
//!   ([`Progress::advancing`]), so a UI keeps a clock or a seek bar moving between answers by
//!   interpolating ([`Progress::position_at`]) at any frame rate, and asks again only to stay
//!   true: after each of the session's events (a pause, a seek, a track change), once more a
//!   little over [`POSITION_GRAIN`] after it (the player takes the position that often, so
//!   the answer right after an event may predate it), and every second or so while it shows
//!   the position (a stall it can't foresee stops it). The text UI asks once a second while
//!   its overlay shows the file playing, and at once and a grain later after a key or a
//!   session's event; it doesn't interpolate.

use std::time::Duration;

use super::tracks::{AudioTrack, SubtitleTrack};

/// An exact rate as a fraction: frames a second (24000/1001), a refresh rate in Hz
/// (148 500 000 / 6 187 500 for 24 Hz). Never zero in either part, so a UI divides by
/// [`Rational::den`] freely; kept as given, not reduced (two rationals of one rate may differ).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rational {
    num: u64,
    den: u64,
}

impl Rational {
    /// `num/den`, if both are above zero (a file's `0/0` or `x/0` rate is no rate: `None`).
    pub fn new(num: u64, den: u64) -> Option<Rational> {
        (num > 0 && den > 0).then_some(Rational { num, den })
    }

    /// The numerator, above zero.
    pub fn num(self) -> u64 {
        self.num
    }

    /// The denominator, above zero.
    pub fn den(self) -> u64 {
        self.den
    }
}

/// A reading of `CLOCK_MONOTONIC`, in nanoseconds: the clock of DRM's page-flip events, of
/// ALSA's timestamps and of the `now` the core gives a front end, so a UI compares it with its
/// own reading of that clock (`clock_gettime(CLOCK_MONOTONIC)`, a flip event's time). It
/// doesn't run while the box sleeps; a UI never compares readings across a suspend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Monotonic(u64);

impl Monotonic {
    pub const fn from_nanos(nanos: u64) -> Monotonic {
        Monotonic(nanos)
    }

    pub const fn nanos(self) -> u64 {
        self.0
    }

    /// A reading given as the time since the clock's start, as the core's `now` is (beyond
    /// `u64::MAX` nanoseconds, some 584 years, it saturates).
    pub fn from_duration(since_start: Duration) -> Monotonic {
        Monotonic(u64::try_from(since_start.as_nanos()).unwrap_or(u64::MAX))
    }

    /// The time since the clock's start.
    pub fn as_duration(self) -> Duration {
        Duration::from_nanos(self.0)
    }

    /// How long after `earlier` this reading is; zero when it isn't after it.
    pub fn saturating_since(self, earlier: Monotonic) -> Duration {
        Duration::from_nanos(self.0.saturating_sub(earlier.0))
    }
}

/// A picture's dynamic range: of the video, or of the output as signalled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dynamic {
    Sdr,
    /// HDR10: SMPTE ST 2084 (PQ), static metadata.
    Hdr10,
    /// Hybrid log-gamma.
    Hlg,
}

/// What a session's file is: told once ([`super::PlaybackEvent::Media`]), when the core has
/// read it and before the file plays.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Media {
    /// None when the file doesn't say.
    pub duration: Option<Duration>,
    pub video: VideoStream,
    /// The file's chapters, in order, on the position's timeline (at most 999); empty when it
    /// has none.
    pub chapters: Vec<Chapter>,
    /// How far a chapter step ([`super::PlaybackRequest::Chapter`]) goes in this file when it
    /// has fewer than two chapters: the setting `player.skip_without_chapters` as the file
    /// opened.
    pub step_without_chapters: Duration,
    /// The audio tracks, in file order.
    pub audio: Vec<AudioTrack>,
    /// The subtitle tracks, in file order, then the files beside the media, then those got
    /// online before and kept for this file. One got while it plays adds a track:
    /// [`super::PlaybackEvent::SubtitleTracks`] has the list from then on.
    pub subtitles: Vec<SubtitleTrack>,
}

/// A chapter: where it starts, and its title as the file gives it (cleaned of control
/// characters, at most 200 characters; muxers often write "Chapter 03" when the disc had
/// none, which a UI may leave out).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Chapter {
    pub start: Duration,
    pub title: String,
}

/// The video stream as the file declares it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct VideoStream {
    /// FFmpeg's name for the codec ("hevc", "h264", "av1"): an identifier.
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub bit_depth: u8,
    /// Frames a second as the file gives it; none when it doesn't.
    pub frame_rate: Option<Rational>,
    pub dynamic: Dynamic,
    /// A Dolby Vision stream (played as its base layer, `dynamic`): its profile and base-layer
    /// compatibility id.
    pub dolby_vision: Option<DolbyVision>,
    pub colour: VideoColour,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DolbyVision {
    pub profile: u8,
    pub compatibility: u8,
}

/// The video's colour as the file tags it, and what the core assumes where it doesn't.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VideoColour {
    /// As the file gives them (`Unspecified` where it gives none).
    pub tagged: ColourTags,
    /// What the core takes the stream to be where its tags don't say, by its size, depth and
    /// dynamic (BT.2020 for HDR and above-8-bit UHD, BT.709 for HD, BT.601 for SD, limited
    /// range). The video plane's matrix is `assumed.matrix` whenever `tagged.matrix` is none
    /// of BT.709, BT.470 BG, SMPTE 170M and BT.2020: `Unspecified`, a reserved code point
    /// (`Other(n)`), or a matrix the plane has no setting for (FCC, SMPTE 240M, YCgCo, ...);
    /// its range is `assumed.range` unless `tagged.range` is `Full`. The core converts neither
    /// primaries nor transfer, so for those `assumed` is what an untagged stream is taken to be
    /// (and an `Other(n)` is as untagged). A UI may say "assumed" for any tag not given.
    pub assumed: ColourTags,
}

/// A stream's colour tags, by ITU-T H.273's code points (FFmpeg's numbering).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ColourTags {
    pub primaries: Primaries,
    pub transfer: Transfer,
    pub matrix: Matrix,
    pub range: ColourRange,
}

/// The colour primaries (H.273 `ColourPrimaries`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Primaries {
    Unspecified,
    Bt709,
    /// BT.470 System M.
    Bt470M,
    /// BT.601 625-line.
    Bt470Bg,
    /// BT.601 525-line.
    Smpte170M,
    Smpte240M,
    Film,
    Bt2020,
    /// SMPTE ST 428-1 (CIE 1931 XYZ).
    Smpte428,
    DciP3,
    DisplayP3,
    Ebu3213,
    /// A code point not named here (reserved, or newer).
    Other(u8),
}

/// The transfer characteristics (H.273 `TransferCharacteristics`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Transfer {
    Unspecified,
    Bt709,
    /// Gamma 2.2.
    Bt470M,
    /// Gamma 2.8.
    Bt470Bg,
    /// BT.601.
    Smpte170M,
    Smpte240M,
    Linear,
    Log100,
    Log316,
    /// xvYCC.
    Iec61966_2_4,
    Bt1361,
    /// sRGB.
    Iec61966_2_1,
    Bt2020_10,
    Bt2020_12,
    /// SMPTE ST 2084.
    Pq,
    Smpte428,
    /// ARIB STD-B67.
    Hlg,
    /// A code point not named here.
    Other(u8),
}

/// The matrix coefficients (H.273 `MatrixCoefficients`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Matrix {
    /// The identity: RGB, or XYZ.
    Rgb,
    Bt709,
    Unspecified,
    Fcc,
    /// BT.601 625-line.
    Bt470Bg,
    /// BT.601 525-line.
    Smpte170M,
    Smpte240M,
    YCgCo,
    Bt2020Ncl,
    Bt2020Cl,
    Smpte2085,
    ChromaDerivedNcl,
    ChromaDerivedCl,
    ICtCp,
    /// A code point not named here.
    Other(u8),
}

/// The sample range.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColourRange {
    Unspecified,
    /// 16..235 at 8 bits.
    Limited,
    Full,
}

/// How the video is decoded ([`super::PlaybackEvent::Decoding`]): when the decoder is made,
/// and again when it changes (a hardware decoder falling back to software at the first frame,
/// a deinterlacer starting).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Decoding {
    /// The Pi's HEVC block; its frames go to the plane uncopied.
    Hardware,
    /// FFmpeg on the CPU, each frame copied (or converted) into a buffer the plane shows.
    Software(SoftwareDecoding),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SoftwareDecoding {
    /// FFmpeg's decoder ("h264", "libdav1d", "hevc"): an identifier.
    pub decoder: String,
    /// The threads it was given.
    pub threads: u32,
    /// How it uses them.
    pub threading: Threading,
    /// How frames reach the plane; none until the first frame says.
    pub conversion: Option<Conversion>,
    /// Interlaced frames are deinterlaced (a frame per field).
    pub deinterlacing: bool,
}

/// How a software decoder uses its threads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Threading {
    /// One thread a frame.
    Frame,
    /// One frame's slices on several threads.
    Slice,
    /// One thread, or the decoder doesn't say.
    Unknown,
}

/// How a software-decoded frame reaches the plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Conversion {
    /// Copied as it is: the plane takes the decoder's format.
    Copied,
    /// Converted (libswscale) to a format the plane takes.
    Converted,
}

/// The display as the core set it for the session's file ([`super::PlaybackEvent::Output`]):
/// after the mode is set, and again when it changes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Output {
    /// The mode on screen.
    pub mode: OutputMode,
    /// The mode the core asked for; `mode` differs when the TV refused it and a fallback was
    /// taken (the session's [`super::PlaybackEvent::Fallback`] said which).
    pub asked: OutputMode,
    /// How the mode was chosen for the video.
    pub matched: ModeMatch,
    /// What the output signals: SDR, PQ or HLG.
    pub dynamic: Dynamic,
    /// What the core asked to signal (it differs after the HDR fallback).
    pub asked_dynamic: Dynamic,
    /// The connector's `max bpc`, the bit depth on the wire at most; none when it has none.
    pub max_bpc: Option<u8>,
    /// The connector's colorimetry as the kernel names the value of its `Colorspace`
    /// property ("BT2020_RGB", "Default"): an identifier; none when it has none.
    pub colorimetry: Option<String>,
    /// The pixel encoding on the wire, where the driver says (Tern's doesn't yet).
    pub encoding: Option<PixelEncoding>,
    /// The static HDR metadata sent; none for SDR.
    pub metadata: Option<HdrMetadata>,
    /// HDR video sent as SDR: why. None when the video is SDR, or goes out as it is.
    pub sdr: Option<SdrReason>,
}

/// A display mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OutputMode {
    pub width: u32,
    pub height: u32,
    /// The exact refresh rate in Hz (the pixel clock over the frame's pixels); none when
    /// the mode doesn't give it.
    pub refresh: Option<Rational>,
    pub interlaced: bool,
}

/// How the mode was chosen for the video: its refresh against the frame rate, its size against
/// the UI mode's and the content's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ModeMatch {
    pub rate: RateMatch,
    pub size: SizeMatch,
    /// The refresh rate is adjusted to the video (the settings' "Adjust refresh rate"); when
    /// not, the screen's rate stays, and `rate` says how well it happens to fit.
    pub adjusting: bool,
}

/// The refresh against the frame rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RateMatch {
    /// Equal: each frame shown once.
    Exact,
    /// A whole multiple: each frame shown this many times.
    Multiple(u32),
    /// Neither: frames are dropped or repeated to follow the clock.
    None,
}

/// The mode's size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SizeMatch {
    /// The UI mode's.
    Ui,
    /// The content's resolution (720p, 1080p, 2160p), another than the UI mode's.
    Content,
    /// Another (taken for its refresh rate).
    Other,
}

/// The pixel encoding on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PixelEncoding {
    Rgb,
    Ycbcr444,
    Ycbcr422,
    Ycbcr420,
}

/// The static HDR metadata sent to the TV (CTA-861.3), in the infoframe's units.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HdrMetadata {
    pub eotf: Eotf,
    /// x, y of the mastering display's primaries, R, G, B, in units of 0.00002; zeros when
    /// the file gives none.
    pub primaries: [(u16, u16); 3],
    pub white_point: (u16, u16),
    /// The mastering display's luminance: the highest in cd/m², the lowest in 0.0001 cd/m².
    pub max_luminance: u16,
    pub min_luminance: u16,
    /// MaxCLL and MaxFALL in cd/m²; 0 when unknown.
    pub max_cll: u16,
    pub max_fall: u16,
}

/// The transfer function signalled (CTA-861.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Eotf {
    Sdr,
    /// Traditional gamma, HDR luminance range.
    HdrGamma,
    /// SMPTE ST 2084.
    Pq,
    Hlg,
}

/// Why HDR video goes out as SDR.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SdrReason {
    /// HDR output is off (the settings' HDR10 or HLG switch, or `TERN_HDR=off`).
    Off,
    /// The connector has no `HDR_OUTPUT_METADATA` property.
    NoHdrProperty,
    /// The TV's EDID has no HDR static metadata block.
    NoHdrBlock,
    /// The TV doesn't list SMPTE ST 2084 (PQ).
    NoPq,
    /// The TV doesn't list HLG.
    NoHlg,
    /// The TV (or the driver) refused the HDR mode and the core fell back to SDR.
    Refused,
}

/// How often the player takes the position a [`Progress`] answers with (its presenter, as it
/// shows frames): an answer's position is at most this old, and `at` says exactly how old.
/// An answer asked right after a session's event may predate the event (the position before
/// a seek, a little before a pause): a UI that needs the position the event made asks again a
/// little over this later, as the text UI does.
pub const POSITION_GRAIN: Duration = Duration::from_millis(200);

/// The playback's clock and counters, as asked for ([`super::PlaybackRequest::Progress`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Progress {
    pub state: PlayState,
    /// Where playback is, from the file's start: the playback clock's position when the player
    /// last took it (every [`POSITION_GRAIN`] as it presents frames).
    pub position: Duration,
    /// When `position` was taken, on `CLOCK_MONOTONIC`; the time of the answer when nothing
    /// was taken yet (opening: `position` zero). Up to [`POSITION_GRAIN`] before the answer,
    /// so it may precede the session's last event: right after `Seeked` the position may be
    /// the one before the seek, and `advancing` too; after `Paused` it may be up to a grain
    /// short of where the picture stopped. Such an answer is stale: a UI asks again a little
    /// over a grain after the event (and, interpolating, doesn't step back by less than a
    /// grain at a pause).
    pub at: Monotonic,
    /// The playback clock ran when `position` was taken, and the session plays: false while
    /// paused, opening, seeking (until the new position's first frame), or refilling after the
    /// audio ran dry, though the state may say [`PlayState::Playing`]. Only then does the
    /// position move on with the time since `at`. The clock is what runs, not the picture:
    /// a file without audio plays on the system clock, which runs on through a source that
    /// stalls (the picture waits, then frames are dropped to catch up), so `advancing` stays
    /// true through such a stall; with audio, a stall that runs the sound dry stops it.
    pub advancing: bool,
    /// The chapter `position` is in (an index into [`Media::chapters`]), when the file has
    /// chapters to move between (two or more) and `position` is past the first's start.
    pub chapter: Option<u32>,
    pub counters: Counters,
    /// The audio's position minus the video's at the last frame shown, in microseconds; how
    /// far a decoder that can't keep up trails the sound.
    pub av_offset_micros: i64,
}

impl Progress {
    /// Where playback is at `now` (a reading of the clock `at` is on), interpolated:
    /// `position` plus the time since `at` while `advancing`, else `position`; kept within
    /// `duration` (the file's, [`Media::duration`], when it gives one: the clock may run on
    /// past the end until `Ended` comes), and never before `position` (a duration shorter than
    /// the file plays doesn't take it back). The playback clock runs at one second a second,
    /// so a UI may draw this on every frame; it asks again after each session event, a grain
    /// later, and about once a second (a stall the player didn't know of yet goes on moving
    /// here until then).
    pub fn position_at(&self, now: Monotonic, duration: Option<Duration>) -> Duration {
        let moved = if self.advancing {
            self.position.saturating_add(now.saturating_since(self.at))
        } else {
            self.position
        };
        duration.map_or(moved, |d| moved.min(d)).max(self.position)
    }
}

/// Where a session's file stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlayState {
    /// Not started yet.
    Opening,
    Playing,
    Paused,
}

/// Counters since the file was opened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Counters {
    /// Frames shown, each on its own refresh.
    pub shown: u64,
    /// Frames skipped to keep up with the clock.
    pub dropped: u64,
    /// Of `dropped`, those a software decoder was too slow for.
    pub dropped_decoding: u64,
    /// Of `dropped`, those dropped in one jump after a stall.
    pub dropped_in_jumps: u64,
    /// Refreshes that showed the frame before again.
    pub repeated: u64,
    /// Commits that missed their refresh.
    pub late: u64,
    /// Frames the decoder flagged corrupt (shown anyway).
    pub corrupt: u64,
    /// Packets the decoder refused (skipped).
    pub decode_errors: u64,
    /// Times the audio ran dry.
    pub audio_underruns: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rational_is_never_zero() {
        assert_eq!(Rational::new(0, 1001), None);
        assert_eq!(Rational::new(24_000, 0), None);
        assert_eq!(Rational::new(0, 0), None);
        let film = Rational::new(24_000, 1001).expect("a rate");
        assert_eq!((film.num(), film.den()), (24_000, 1001));
    }

    /// The clock moves with the time since the position was taken only while it advances;
    /// a reading before `at` moves it nowhere.
    #[test]
    fn a_ui_interpolates_the_position_while_it_advances() {
        let at = Monotonic::from_duration(Duration::from_secs(1000));
        assert_eq!(at.nanos(), 1_000_000_000_000);
        assert_eq!(at.as_duration(), Duration::from_secs(1000));
        let p = Progress {
            state: PlayState::Playing,
            position: Duration::from_secs(60),
            at,
            advancing: true,
            chapter: None,
            counters: Counters::default(),
            av_offset_micros: 0,
        };
        let later = Monotonic::from_nanos(at.nanos() + 16_683_333);
        assert_eq!(
            p.position_at(later, None),
            Duration::from_secs(60) + Duration::from_nanos(16_683_333)
        );
        assert_eq!(
            p.position_at(Monotonic::from_nanos(at.nanos() - 5), None),
            p.position
        );
        assert_eq!(later.saturating_since(at), Duration::from_nanos(16_683_333));
        assert_eq!(at.saturating_since(later), Duration::ZERO);
        for still in [
            Progress {
                advancing: false,
                ..p
            },
            Progress {
                state: PlayState::Paused,
                advancing: false,
                ..p
            },
        ] {
            assert_eq!(still.position_at(later, None), p.position, "{still:?}");
        }
        assert_eq!(
            Monotonic::from_duration(Duration::MAX),
            Monotonic::from_nanos(u64::MAX)
        );
    }

    /// Interpolated, the position stops at the file's duration (the clock may run on to the
    /// `Ended`), and never goes below the answer's own position, whatever the duration says.
    #[test]
    fn the_interpolated_position_keeps_within_the_duration_and_never_goes_back() {
        let at = Monotonic::from_duration(Duration::from_secs(50));
        let p = Progress {
            state: PlayState::Playing,
            position: Duration::from_secs(5395),
            at,
            advancing: true,
            chapter: None,
            counters: Counters::default(),
            av_offset_micros: 0,
        };
        let ten_later = Monotonic::from_duration(Duration::from_secs(60));
        let length = Some(Duration::from_secs(5400));
        assert_eq!(p.position_at(ten_later, length), Duration::from_secs(5400));
        assert_eq!(p.position_at(ten_later, None), Duration::from_secs(5405));
        let early = Monotonic::from_duration(Duration::from_secs(52));
        assert_eq!(p.position_at(early, length), Duration::from_secs(5397));
        // a file that plays past the duration it gives: never back from the answer
        let short = Some(Duration::from_secs(5000));
        assert_eq!(p.position_at(ten_later, short), p.position);
        assert_eq!(p.position_at(at, short), p.position);
        let still = Progress {
            advancing: false,
            ..p
        };
        assert_eq!(still.position_at(ten_later, short), p.position);
        assert_eq!(still.position_at(ten_later, length), p.position);
    }
}
