// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A session's audio and subtitle tracks, which of them plays and how (ADR-0011's step 9).
//!
//! The tracks come once, in [`super::status::Media`], when the core has read the file (a
//! subtitle got online later adds one: [`super::PlaybackEvent::SubtitleTracks`]); what plays
//! comes as [`AudioState`] and [`SubtitleState`] (the events
//! [`super::PlaybackEvent::Audio`] and [`super::PlaybackEvent::Subtitles`]) at the start, at each
//! change and as the answer to each track request. A track is named by its [`TrackId`], stable
//! for the session. Nothing here is worded: codecs and languages are the identifiers the file
//! and FFmpeg give, the reasons are typed, and a UI says them as it likes.

/// A track within a session: the index the file gives the stream (what tools such as
/// `ffprobe` number it by); a subtitle file beside the media is numbered after the file's own
/// streams, one got online after those. The same for the whole session; another session's ids say nothing about this one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TrackId(pub u32);

/// What the file says about a track (its dispositions).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TrackFlags {
    /// The file's default track.
    pub default: bool,
    /// Forced subtitles: what shows even to someone who understands the audio (signs, a
    /// foreign-language scene). Subtitles only.
    pub forced: bool,
    /// Meant for the hearing impaired (subtitles: SDH).
    pub hearing_impaired: bool,
    /// Meant for the visually impaired. Audio only.
    pub visual_impaired: bool,
    /// A commentary. Audio only: from the disposition, or a title saying so.
    pub commentary: bool,
    /// An audio description (for the visually impaired). Audio only: from the disposition, or
    /// a title saying so.
    pub descriptions: bool,
}

/// An audio format that can go to the sink as it is (IEC 61937), DTS-HD's two kinds apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Bitstream {
    Ac3,
    Eac3,
    TrueHd,
    /// DTS (its core alone, types I to III).
    Dts,
    /// DTS-HD Master Audio (lossless).
    DtsHdMa,
    /// DTS-HD High Resolution Audio.
    DtsHdHra,
}

/// A channel layout by its speakers: 5.1 is five main channels and one LFE.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Layout {
    pub main: u8,
    pub lfe: u8,
}

/// Channels folded together because the sink has fewer speakers: from the stream's layout to
/// the PCM's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Downmix {
    pub from: Layout,
    pub to: Layout,
}

/// An audio track as the file declares it, and whether and how it can play here.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AudioTrack {
    pub id: TrackId,
    /// FFmpeg's name for the codec ("truehd", "eac3", "aac", "dts"): an identifier, not words.
    pub codec: String,
    /// The format the stream is, when it can go out as IEC 61937 (DTS-HD's kind told apart);
    /// none for the rest (AAC, FLAC, PCM, Opus, ...).
    pub bitstream: Option<Bitstream>,
    /// The stream says it carries Dolby Atmos (TrueHD or E-AC-3 with object audio).
    pub atmos: bool,
    pub channels: u8,
    /// The layout of its channels, from the file's channel mask when it gives one.
    pub layout: Option<Layout>,
    /// The sample rate in Hz; none when the file doesn't say.
    pub rate: Option<u32>,
    /// The language as the file tags it, usually an ISO 639-2 code ("eng"), sometimes BCP 47
    /// ("en-US"); empty when it has none.
    pub language: String,
    /// The language's ISO 639-2/T code as the core reads `language` ("deu" for "ger" or "de",
    /// "eng" for "en-US"), which the core's language settings match by: none when the tag names
    /// no language (empty, "und", not a code).
    pub language_code: Option<String>,
    /// The title as the file gives it (cleaned of control characters, at most 200 characters);
    /// empty when none.
    pub title: String,
    pub flags: TrackFlags,
    /// Whether it can play on this box and sink, and how: what the core would do with it if it
    /// were chosen, decided with the settings and the sink's ELD as they were when the file
    /// opened. It isn't told again while the file plays, though the settings may change (a
    /// selection is decided with them as they are then) and so may the sink (another receiver
    /// switched in; the core reads the ELD as a file opens): the answer to a selection is the
    /// truth, a [`super::Refusal::NotPlayable`] for a track that no longer plays here, or an
    /// [`AudioState`] whose delivery, or failure, says how it went.
    pub playable: Playable,
}

/// Whether an audio track can play here, and how (the core's choice for it alone).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Playable {
    /// Passed through as `format`; a DTS-HD track the sink can't take whole may go as its DTS
    /// core (`format` [`Bitstream::Dts`]), `not_whole` saying why not as DTS-HD.
    Passthrough {
        format: Bitstream,
        not_whole: Option<NotPassed>,
    },
    /// Decoded to PCM; `not_passed` says why it isn't passed through, for a bitstream format
    /// (none for the formats that never are, and for one whose decoding sounds better here).
    Decoded { not_passed: Option<PassRefusal> },
    /// Neither: why not passed through (a bitstream format only), and why not decoded.
    No {
        not_passed: Option<PassRefusal>,
        not_decoded: NotDecoded,
    },
}

/// Why a bitstream track isn't passed through.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PassRefusal {
    /// Why not in its own format.
    pub why: NotPassed,
    /// For DTS-HD: why its DTS core can't go either.
    pub core: Option<NotPassed>,
}

/// Why a format isn't passed through: the first of the checks it fails, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NotPassed {
    /// Passthrough is off for every format (the settings, or `TERN_PASSTHROUGH`).
    AllOff,
    /// Passthrough is off for this format.
    FormatOff,
    /// The HDMI output has no IEC 61937 rate for the track's sample rate.
    NoLinkRate,
    /// The sink's ELD doesn't list the format.
    NotListed,
    /// The sink's ELD lists the format but allows no PCM stream of the rate and channels the
    /// format needs on the link, so the kernel's HDMI audio driver would refuse it.
    DriverRefuses { rate: u32, channels: u8 },
}

/// Why a track can't be decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NotDecoded {
    /// FFmpeg has no decoder for it.
    NoDecoder,
    /// The file gives no channel count or no rate.
    NoChannelsOrRate,
    /// More channels than the core decodes (`max`).
    TooManyChannels { max: u8 },
}

/// Who chose what plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChosenBy {
    /// The core, when the file opened (by the settings: languages, formats, the mode), or
    /// following the audio (forced subtitles in the new audio's language).
    Core,
    /// A request: a cycle, a selection, a mode.
    Request,
}

/// How the audio goes out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Delivery {
    /// As IEC 61937 in `format` (a DTS-HD track's DTS core: [`Bitstream::Dts`]), on an HDMI
    /// PCM stream of `rate` Hz and `channels` (8 at 192 kHz for high bitrate audio, `hbr`).
    Passthrough {
        format: Bitstream,
        rate: u32,
        channels: u8,
        hbr: bool,
    },
    /// Decoded to PCM of `rate` Hz and `channels` (2, 4, 6 or 8), with the channels folded
    /// together (`downmix`) when the sink has fewer speakers than the track.
    Decoded {
        rate: u32,
        channels: u8,
        downmix: Option<Downmix>,
    },
}

/// The audio output failed: the file plays on silent (the session's
/// [`super::PlaybackEvent::Fallback`] said so when it happened).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OutputFailure {
    /// The system's error number, when there is one.
    pub errno: Option<i32>,
}

/// Which audio track plays, and how.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AudioState {
    /// The track that plays; none when none does (the file has no audio track, or none can
    /// play here: their [`Playable::No`] says why).
    pub track: Option<TrackId>,
    /// How it goes out (why it is decoded: the track's [`Playable`]); none with no track.
    pub delivery: Option<Delivery>,
    /// The output failed after it was chosen: no sound, the delivery as it was meant.
    pub failed: Option<OutputFailure>,
    pub chosen_by: ChosenBy,
}

/// Where a subtitle track comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SubtitleOrigin {
    /// A stream of the media file.
    Stream,
    /// A file beside the media, not a stream of the media file.
    Beside,
    /// Got online ([`crate::subtitles`]) and kept on the box for this file: always text, its
    /// language with its variant (`por-BR`), its title the release it was made for as the
    /// provider says (may be empty; dots between its words).
    Online,
}

/// A subtitle track as the file declares it (or a subtitle file beside the media, or one got
/// online).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SubtitleTrack {
    pub id: TrackId,
    /// FFmpeg's name for the codec ("hdmv_pgs_subtitle", "subrip", "ass"): an identifier.
    pub codec: String,
    /// Pictures (PGS, VobSub, DVB, XSUB) rather than text.
    pub pictures: bool,
    /// Its pictures carry a forced flag each (PGS, VobSub): forced only can show just those.
    pub forced_pictures: bool,
    /// The language as the file tags it (a file beside the media: as its name says); empty
    /// when none.
    pub language: String,
    /// The language's ISO 639-2/T code, as for [`AudioTrack::language_code`].
    pub language_code: Option<String>,
    pub title: String,
    pub flags: TrackFlags,
    pub origin: SubtitleOrigin,
    /// The core can show it (FFmpeg has a decoder for it).
    pub playable: bool,
}

/// What subtitles show: by mode, the forced ones only, or a whole track.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SubtitleSelection {
    /// None.
    Off,
    /// Forced subtitles only, in the audio's language: a track flagged forced, or a picture
    /// track's pictures marked forced (`pictures_only`); none when the file has neither.
    Forced(Option<ForcedTrack>),
    /// A whole track.
    Track(TrackId),
}

/// The track forced only shows from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ForcedTrack {
    pub track: TrackId,
    /// Only its pictures marked forced (a full PGS or VobSub track), not all of it.
    pub pictures_only: bool,
}

/// What subtitles show, and whether it works.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SubtitleState {
    pub selection: SubtitleSelection,
    /// The selected track can't be shown (its decoder or the file failed): nothing shows.
    pub failed: Option<SubtitleFailure>,
    pub chosen_by: ChosenBy,
}

/// When the subtitles chosen turned out not to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SubtitleFailure {
    /// As the file opened (the track the core chose).
    Opening,
    /// On a change since (a request's, or the core's for a new audio language).
    Change,
}

/// A subtitle mode ([`super::PlaybackRequest::SetSubtitles`]), as the settings' "Subtitles"
/// has them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SubtitleMode {
    /// No subtitles.
    Off,
    /// Forced subtitles in the audio's language only (they follow the audio when it changes).
    ForcedOnly,
    /// The best whole track: in the preferred subtitle language, else the audio's.
    On,
}
