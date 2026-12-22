// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Subtitles found online (docs/decisions/0021-subtitles-found-online.md): a language picked
//! while a file plays, and the core gets the subtitle that fits that file, checks it against
//! the film, keeps it on the box and shows it. Nothing is asked online but by a
//! [`SubtitlesRequest::Find`].
//!
//! # The flow
//!
//! 1. A UI's subtitle list is the session's tracks ([`crate::playback::status::Media`], as
//!    [`crate::playback::PlaybackEvent::SubtitleTracks`] last changed them): the file's own,
//!    those beside it, and the ones got online before ([`crate::playback::tracks::SubtitleOrigin`]
//!    tells which). Its last row, "get more", asks for the [`Offer`]
//!    ([`SubtitlesRequest::Offer`], answered at once, nothing sent anywhere): whether a key is
//!    there, and the languages, the user's own first.
//! 2. A language picked is a [`SubtitlesRequest::Find`] for the current session, every line or
//!    the forced ones only ([`Content`]). While it runs the core tells each [`Step`].
//! 3. It ends once, with [`SubtitlesEvent::Found`]: the subtitle is on the screen, or why
//!    there is none. Before a success come the session's own events: the list with the new
//!    track in it (`PlaybackEvent::SubtitleTracks`), then what shows
//!    (`PlaybackEvent::Subtitles`, chosen by a request).
//!
//! The same language and content asked again gets the next best, never one tried before for
//! this file (kept with the file, across restarts); [`FindError::AllTried`] once there is no
//! other. What was got stays in the file's track list from then on, and is chosen with the
//! playback requests as any track is.
//!
//! # The rules
//!
//! - One search at a time: a `Find` while another runs ends that one first
//!   ([`FindError::Cancelled`]). A [`SubtitlesRequest::Cancel`] ends the one it names the same
//!   way; for one not running (it ended meanwhile) it does nothing: its end was told.
//! - The session's end ends its search ([`FindError::SessionOver`]). A `Find` for a session
//!   that isn't current is refused ([`Refusal::NotCurrent`]).
//! - Playback goes on throughout: a search never pauses the file nor changes what shows until
//!   the new subtitle is ready.
//! - A download counts against the provider's daily limit whether it fits or not; the core
//!   makes two at most for one `Find`.
//!
//! # The settings
//!
//! `library.opensubtitles_key`, `library.opensubtitles_user` and
//! `library.opensubtitles_password` ([`crate::settings`], "The library's"). A search needs the
//! key; the account is optional and raises the daily limit.

use std::time::Duration;

use crate::playback::SessionId;
use crate::playback::tracks::TrackId;

/// The subtitles' fake, for a UI's tests: behind the `fake` feature (`crate::fake`).
#[cfg(any(test, feature = "fake"))]
pub mod fake;

/// A request's id, minted by the UI (a new one each time: a counter will do); the core answers
/// under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FindId(pub u64);

/// A language subtitles are searched in. A UI names it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Language {
    /// ISO 639-2/T, as [`crate::playback::tracks::SubtitleTrack::language_code`] (`por`).
    pub code: String,
    /// Where the provider keeps a language's variants apart, the variant's region: ISO 3166-1
    /// (`BR`, `PT`; `CN` for simplified Chinese, `TW` for traditional, `HK` for Cantonese), or
    /// UN M.49 (`419`: Latin America). None for the language as such.
    pub region: Option<String>,
}

impl Language {
    pub fn new(code: &str, region: Option<&str>) -> Language {
        Language {
            code: code.into(),
            region: region.map(str::to_string),
        }
    }

    /// `por-BR`, `eng`: as [`crate::playback::tracks::SubtitleTrack::language`] has it for a
    /// subtitle got online.
    pub fn tag(&self) -> String {
        match &self.region {
            Some(r) => format!("{}-{r}", self.code),
            None => self.code.clone(),
        }
    }
}

/// Every language the core offers ([`Offer::languages`] is these in another order), so that a
/// UI's tests can check it has a name for each.
pub const LANGUAGES: [(&str, Option<&str>); 70] = [
    ("afr", None),
    ("sqi", None),
    ("ara", None),
    ("hye", None),
    ("aze", None),
    ("eus", None),
    ("bel", None),
    ("ben", None),
    ("bos", None),
    ("bre", None),
    ("bul", None),
    ("mya", None),
    ("cat", None),
    ("zho", Some("CN")),
    ("zho", Some("TW")),
    ("zho", Some("HK")),
    ("hrv", None),
    ("ces", None),
    ("dan", None),
    ("nld", None),
    ("eng", None),
    ("epo", None),
    ("est", None),
    ("fin", None),
    ("fra", None),
    ("glg", None),
    ("kat", None),
    ("deu", None),
    ("ell", None),
    ("heb", None),
    ("hin", None),
    ("hun", None),
    ("isl", None),
    ("ind", None),
    ("gle", None),
    ("ita", None),
    ("jpn", None),
    ("kan", None),
    ("kaz", None),
    ("khm", None),
    ("kor", None),
    ("lav", None),
    ("lit", None),
    ("ltz", None),
    ("mkd", None),
    ("msa", None),
    ("mal", None),
    ("mon", None),
    ("nor", None),
    ("oci", None),
    ("fas", None),
    ("pol", None),
    ("por", Some("BR")),
    ("por", Some("PT")),
    ("ron", None),
    ("rus", None),
    ("srp", None),
    ("sin", None),
    ("slk", None),
    ("slv", None),
    ("spa", None),
    ("spa", Some("419")),
    ("swe", None),
    ("tgl", None),
    ("tam", None),
    ("tel", None),
    ("tha", None),
    ("tur", None),
    ("ukr", None),
    ("vie", None),
];

/// [`LANGUAGES`] with those of `preferred` (ISO 639-2/T codes, earliest first) before the rest,
/// and how many of them those are: [`Offer::languages`] and [`Offer::preferred`]. A code
/// offered nowhere is passed over.
pub fn languages(preferred: &[String]) -> (Vec<Language>, usize) {
    let mut out: Vec<Language> = Vec::with_capacity(LANGUAGES.len());
    for code in preferred {
        if out.iter().any(|l| l.code == *code) {
            continue;
        }
        let variants = LANGUAGES.iter().filter(|(c, _)| c == code);
        out.extend(variants.map(|(c, r)| Language::new(c, *r)));
    }
    let own = out.len();
    for (c, r) in &LANGUAGES {
        if !out[..own].iter().any(|l| l.code == *c) {
            out.push(Language::new(c, *r));
        }
    }
    (out, own)
}

/// What a subtitle holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Content {
    /// Every line (one for the hearing impaired only when no other fits as well).
    #[default]
    Full,
    /// Only what shows to someone who understands the audio: signs, a foreign-language scene.
    ForcedOnly,
}

/// What a UI asks about subtitles online. Each names its answers by an id of the UI's.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SubtitlesRequest {
    /// Whether online search is set up, and the languages. Answered at once
    /// ([`SubtitlesEvent::Offer`]); nothing is sent to the provider.
    Offer { id: FindId },
    /// Find the subtitle that fits this session's file in this language (one of
    /// [`Offer::languages`]), get it and show it. Answered [`SubtitlesEvent::Step`] as it goes
    /// and [`SubtitlesEvent::Found`] once, or [`SubtitlesEvent::Refused`].
    Find {
        id: FindId,
        session: SessionId,
        language: Language,
        content: Content,
    },
    /// End the `Find` of this id: its `Found` comes with [`FindError::Cancelled`]. Nothing
    /// when it isn't running.
    Cancel { id: FindId },
}

impl SubtitlesRequest {
    pub fn id(&self) -> FindId {
        match self {
            SubtitlesRequest::Offer { id }
            | SubtitlesRequest::Find { id, .. }
            | SubtitlesRequest::Cancel { id } => *id,
        }
    }
}

/// The provider's key, as the box has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyState {
    /// None: a `Find` would fail [`FindError::NoKey`]. A UI says what is missing.
    Missing,
    /// One is set (not said to work: only a search tells).
    Set,
    /// The provider refused it at the last search; a `Find` tries it again.
    Refused,
}

/// The optional account with the provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AccountState {
    /// None (or a name without a password, a password without a name): downloads count as a
    /// guest's.
    None,
    Set,
    /// The provider refused the name or the password at the last search, which went on as a
    /// guest's (the lower limit); the core doesn't try them again until one of them changes.
    Refused,
}

/// What online search offers now.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Offer {
    pub key: KeyState,
    pub account: AccountState,
    /// The user's languages first (`player.subtitle_language`'s, then
    /// `player.audio_language`'s, each once, a language with variants all of them together),
    /// then every other of [`LANGUAGES`], in its order (a UI sorts those by its names).
    pub languages: Vec<Language>,
    /// How many of `languages`, from the first, are the user's.
    pub preferred: usize,
}

/// How far a `Find` is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Step {
    /// The file is read for its fingerprint and the provider asked what it has.
    Searching,
    /// The best one is downloaded.
    Downloading,
    /// It is checked against the film (and may lead to another download).
    Checking,
}

/// How sure the match is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Match {
    /// Made for a file named otherwise, or that doesn't say: likely this film's or episode's,
    /// perhaps of another version, so it may be out of time.
    Likely,
    /// Made for a release of the same group, source and edition as the file's name says.
    SameRelease,
    /// Made for this very file: the provider knows it by its fingerprint.
    ThisFile,
}

/// What the check against the film's own subtitle track made of the timing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Timing {
    /// Not compared: the file has no full track with timings to compare with, or they don't
    /// line up clearly enough to say. Shown as it came.
    NotCompared,
    /// Compared, and in time as it came.
    InTime,
    /// Compared, and corrected before it was kept: every cue moved by `shift_millis` (later
    /// when positive), after its times were scaled for another frame rate when `rate` is set.
    Corrected { shift_millis: i64, rate: bool },
}

/// A subtitle found and on the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Shown {
    /// Its track in the session.
    pub track: TrackId,
    pub matched: Match,
    pub timing: Timing,
    /// How many downloads the provider still gives today, when it said.
    pub left_today: Option<u32>,
}

/// Why a `Find` shows nothing. What showed before still does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FindError {
    /// No key is set (`library.opensubtitles_key`): nothing was sent.
    NoKey,
    /// The provider refused the key.
    KeyRefused,
    /// The provider gives this key's downloads only to an account, and none is set
    /// (`library.opensubtitles_user` and `_password`), or it was refused
    /// ([`Offer::account`] tells which).
    AccountNeeded,
    /// The provider can't be reached: no network, or no answer in time.
    NoNetwork,
    /// The provider has nothing for this film or episode in that language (of that content).
    NothingFound,
    /// It has some, and each was tried for this file before.
    AllTried,
    /// The provider gives no more downloads today; it does again in `resets_in`, when it said.
    DailyLimit { resets_in: Option<Duration> },
    /// The provider fails, is too busy, or answers nonsense: try again later.
    Service,
    /// Those downloaded don't fit the film (or aren't subtitles). Asked again, the core goes on
    /// with the next ones.
    NoneFits,
    /// The media file couldn't be read for its size and fingerprint.
    Unreadable,
    /// Got, but the box couldn't keep it or the player couldn't show it.
    Failed,
    /// Ended by a `Cancel` or by another `Find`.
    Cancelled,
    /// The session ended while it ran.
    SessionOver,
}

/// Why a request wasn't taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Refusal {
    /// The session named isn't current.
    NotCurrent,
    /// The language isn't one of [`LANGUAGES`].
    NoSuchLanguage,
    /// The core never saw the request (as [`crate::playback::Refusal::Backlog`]): ask again.
    Backlog,
}

/// What the core tells about subtitles online.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SubtitlesEvent {
    /// The answer to [`SubtitlesRequest::Offer`].
    Offer { id: FindId, offer: Offer },
    /// The `Find` of this id is at this step (`Checking` may be followed by `Downloading`
    /// again, for a second try).
    Step { id: FindId, step: Step },
    /// The `Find` of this id is over: once for each one taken.
    Found {
        id: FindId,
        session: SessionId,
        result: Result<Shown, FindError>,
    },
    /// A request the core didn't take, and why; nothing else answers it.
    Refused {
        request: SubtitlesRequest,
        refusal: Refusal,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn a_language_s_tag_has_its_region() {
        assert_eq!(Language::new("eng", None).tag(), "eng");
        assert_eq!(Language::new("por", Some("BR")).tag(), "por-BR");
    }

    #[test]
    fn the_languages_are_each_once_and_well_formed() {
        let tags: BTreeSet<String> = LANGUAGES
            .iter()
            .map(|(c, r)| Language::new(c, *r).tag())
            .collect();
        assert_eq!(tags.len(), LANGUAGES.len());
        assert!(
            LANGUAGES
                .iter()
                .all(|(c, _)| c.len() == 3 && c.bytes().all(|b| b.is_ascii_lowercase()))
        );
    }

    #[test]
    fn the_user_s_languages_come_first() {
        let (all, own) = languages(&[]);
        assert_eq!((all.len(), own), (LANGUAGES.len(), 0));
        let wanted = ["por", "xxx", "eng", "por"].map(String::from);
        let (all, own) = languages(&wanted);
        let tags: Vec<String> = all.iter().map(Language::tag).collect();
        assert_eq!(own, 3);
        assert_eq!(tags[..4], ["por-BR", "por-PT", "eng", "afr"]);
        assert_eq!(all.len(), LANGUAGES.len());
        assert_eq!(tags.iter().collect::<BTreeSet<_>>().len(), LANGUAGES.len());
    }

    #[test]
    fn the_surer_match_is_the_greater() {
        assert!(Match::ThisFile > Match::SameRelease && Match::SameRelease > Match::Likely);
    }
}
