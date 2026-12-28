// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Playback: what a UI asks of the player, and what the core says each file did.
//!
//! # Sessions
//!
//! A file's playback is a session, under an id the UI mints ([`SessionId`], a new one at each
//! [`PlaybackRequest::Open`]: a counter will do). Every later request names its session, and
//! every [`PlaybackEvent`] names the session it is about, so a UI knows what an event is about
//! before it has asked anything else, and the requests and events of two files never mix.
//!
//! One session at most is current: the one last opened, until it ends. The rules:
//!
//! - **Open** makes its session current and is answered [`PlaybackEvent::Opening`] at once.
//!   A session that was current (opening, playing or paused) is replaced: its
//!   [`PlaybackEvent::Ended`] with [`End::Replaced`] comes first. An `Open` naming the current
//!   session itself is refused ([`Refusal::InUse`]).
//! - **Every other request** naming the current session is carried out in order, after what
//!   was asked before it: asked while the file is still opening, it waits for the open, so
//!   `Open` followed at once by `Play`, `Pause`, `SeekBy` or `Stop` for the same id is valid.
//!   Naming any other session (ended, replaced, never opened), it is refused with
//!   [`Refusal::NotCurrent`]: never carried out, never applied to another session.
//! - **The answers:** the file plays once [`PlaybackEvent::Started`]; a `Play` (allowed at
//!   once after `Open`) is answered [`PlaybackEvent::Resumed`] once carried out, `Pause`
//!   [`PlaybackEvent::Paused`] (each, also when the file was so already), `SeekBy` and
//!   `Chapter` [`PlaybackEvent::Seeking`] then [`PlaybackEvent::Seeked`] (at once for a
//!   chapter step that stays where it is), `Stop` the session's end ([`End::Stopped`]) once
//!   the player has taken it, usually at once. The track requests (`CycleAudio`,
//!   `SelectAudio`; `CycleSubtitles`, `SelectSubtitles`, `SetSubtitles`) are answered with
//!   the state they leave, [`PlaybackEvent::Audio`] or [`PlaybackEvent::Subtitles`], once the
//!   player has carried them out (also when nothing changed: a cycle with nothing else to
//!   play), or refused ([`Refusal::NoSuchTrack`], [`Refusal::NotPlayable`]). `Progress` is
//!   answered at once with [`PlaybackEvent::Progress`]. A request the core can't
//!   carry out is answered [`PlaybackEvent::Refused`] with why, never with silence; a `Stop`
//!   is never refused for a busy player (the core keeps it until the player has room). A
//!   request carried out on a file that ends before it takes effect is answered by that end.
//! - **The file's facts:** what the file is ([`PlaybackEvent::Media`]), how it is decoded,
//!   the display set for it, which tracks play: told on change, in the session's events, from
//!   when the core knows them (after `Opening`, before `Started`); the position and counters
//!   asked for ([`status`]'s comment says which is which, and why).
//! - **The end:** each session that was opened ends exactly once, with
//!   [`PlaybackEvent::Ended`] and its cause, on every path: the player gone ends it
//!   [`End::Failed`] with [`FailureKind::NoPlayer`], and the core's own end (the program
//!   quitting) ends the current session [`End::Stopped`] before the UI is told to go, and
//!   refuses every playback request after it ([`Refusal::NoPlayer`]). After its end no event
//!   names it, except the refusal of a request that does; a UI may then mint the same id
//!   again for a new session.
//! - **Policies:** the core decides what the TV's standby and the TV switching to another
//!   source do. By default each stops the current file, playing, paused or opening: the
//!   standby at once ([`End::TvStandby`]), another source once the TV has stayed there for 3 s
//!   ([`End::SourceLost`]; back on the box sooner, the file goes on). Under a policy that
//!   pauses instead (none chosen by a UI yet), the pause is a [`PlaybackEvent::Paused`] the UI
//!   didn't ask for. The core also stops a file the TV no longer takes the mode of
//!   ([`End::ModeGone`]). Any of these may come at any time, and none is lost to a busy player.

use std::path::PathBuf;

/// The sessions' fake, for a UI's tests: behind the `fake` feature (`crate::fake`).
#[cfg(any(test, feature = "fake"))]
pub mod fake;
pub mod status;
pub mod tracks;

use status::{Decoding, Media, Output, Progress};
use tracks::{AudioState, SubtitleMode, SubtitleState, SubtitleTrack, TrackId};

/// A playback session's id, minted by the UI (a new one at each [`PlaybackRequest::Open`]);
/// every later request and every event about the file name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(pub u64);

/// Which way a chapter step goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChapterStep {
    /// To the next chapter's start.
    Next,
    /// To the start of this chapter, or of the one before in a chapter's first seconds.
    Previous,
}

/// What a UI asks of the player, each for a session (the module's comment says how each is
/// answered).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PlaybackRequest {
    /// Open this file (an entry's path) as a new session, in place of any other. The file
    /// plays once [`PlaybackEvent::Started`]; a [`PlaybackRequest::Play`] after it is allowed
    /// and answered [`PlaybackEvent::Resumed`].
    Open {
        session: SessionId,
        path: PathBuf,
    },
    Play {
        session: SessionId,
    },
    Pause {
        session: SessionId,
    },
    /// From the position by `millis` milliseconds, back when negative.
    SeekBy {
        session: SessionId,
        millis: i64,
    },
    /// To a chapter's start; in a file with fewer than two chapters, by
    /// [`Media::step_without_chapters`].
    Chapter {
        session: SessionId,
        step: ChapterStep,
    },
    /// Stop the file: the session ends ([`End::Stopped`]) once the player has taken it, and
    /// the player goes idle. Never refused for a busy player, nor for a full link: a UI may
    /// rely on a `Stop` it sent for the current session ending that session. The link takes
    /// it whatever waits ([`crate::ui::Core::ask`]); one for a session whose `Stop` already
    /// waits is the same request (one answer: the end).
    Stop {
        session: SessionId,
    },
    /// The next subtitle choice: off, forced only, then each subtitle track that can be
    /// shown, then off. Answered [`PlaybackEvent::Subtitles`].
    CycleSubtitles {
        session: SessionId,
    },
    /// The next audio track that can play (file order, round to the first). Answered
    /// [`PlaybackEvent::Audio`].
    CycleAudio {
        session: SessionId,
    },
    /// Play this audio track (for this file only). Answered [`PlaybackEvent::Audio`], or
    /// refused: [`Refusal::NoSuchTrack`] (not one of the file's audio tracks),
    /// [`Refusal::NotPlayable`] (its [`tracks::Playable::No`]).
    SelectAudio {
        session: SessionId,
        track: TrackId,
    },
    /// Show this subtitle track, all of it (for this file only). Answered
    /// [`PlaybackEvent::Subtitles`], or refused: [`Refusal::NoSuchTrack`],
    /// [`Refusal::NotPlayable`] (the core can't show it).
    SelectSubtitles {
        session: SessionId,
        track: TrackId,
    },
    /// Subtitles by a mode, chosen as when a file opens (for this file only): off, forced only
    /// in the audio's language, or the best track. Answered [`PlaybackEvent::Subtitles`].
    SetSubtitles {
        session: SessionId,
        mode: SubtitleMode,
    },
    /// The position, counters and A/V offset now. Answered at once, [`PlaybackEvent::Progress`]
    /// (while the file opens: the state `Opening`, nothing counted yet).
    Progress {
        session: SessionId,
    },
}

impl PlaybackRequest {
    /// The session the request is for.
    pub fn session(&self) -> SessionId {
        match *self {
            PlaybackRequest::Open { session, .. }
            | PlaybackRequest::Play { session }
            | PlaybackRequest::Pause { session }
            | PlaybackRequest::SeekBy { session, .. }
            | PlaybackRequest::Chapter { session, .. }
            | PlaybackRequest::Stop { session }
            | PlaybackRequest::CycleSubtitles { session }
            | PlaybackRequest::CycleAudio { session }
            | PlaybackRequest::SelectAudio { session, .. }
            | PlaybackRequest::SelectSubtitles { session, .. }
            | PlaybackRequest::SetSubtitles { session, .. }
            | PlaybackRequest::Progress { session } => session,
        }
    }
}

/// What a session did, and what its file is and how it plays, as the core tells it. Owned
/// data, no words ([`status`]'s comment: which facts are told on change, which asked for).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PlaybackEvent {
    /// The session is current and its file is being opened (the answer to its `Open`).
    Opening { session: SessionId },
    /// The file plays from here: opened, the display set for it, the TV given its time to
    /// settle.
    Started { session: SessionId },
    /// Paused (a `Pause`, or a TV policy that pauses at the standby: not the core's default,
    /// which stops).
    Paused { session: SessionId },
    /// Playing again (a `Play`).
    Resumed { session: SessionId },
    /// A seek or a chapter step began: the picture waits for the new position.
    Seeking { session: SessionId },
    /// The seek's picture is there; the file goes on (or stays paused) from it.
    Seeked { session: SessionId },
    /// Something failed and the file goes on without it, by `fallback` (which says what
    /// failed), with the system's error number when there is one.
    Fallback {
        session: SessionId,
        fallback: Fallback,
        errno: Option<i32>,
    },
    /// What the file is: its length, video stream, chapters and tracks. Once, after
    /// `Opening`, before `Started`.
    Media {
        session: SessionId,
        media: Box<Media>,
    },
    /// How the video is decoded: when the decoder is made, and at each change.
    Decoding {
        session: SessionId,
        decoding: Decoding,
    },
    /// The display as set for the file: once its mode is set, and at each change.
    Output {
        session: SessionId,
        output: Box<Output>,
    },
    /// Which audio track plays and how: when the file opens, at each change (the output
    /// failing included), and as the answer to each audio request.
    Audio {
        session: SessionId,
        audio: AudioState,
    },
    /// What subtitles show: when the file opens, at each change (a track that can't be shown
    /// included), and as the answer to each subtitle request.
    Subtitles {
        session: SessionId,
        subtitles: SubtitleState,
    },
    /// The file's subtitle tracks are these now, in place of [`Media::subtitles`]: one was got
    /// online ([`crate::subtitles`]). The tracks there before keep their ids.
    SubtitleTracks {
        session: SessionId,
        tracks: Vec<SubtitleTrack>,
    },
    /// The answer to [`PlaybackRequest::Progress`].
    Progress {
        session: SessionId,
        progress: Progress,
    },
    /// The session is over, for `end`; after this nothing names it but the refusal of a
    /// request that does.
    Ended { session: SessionId, end: End },
    /// A request the core didn't carry out, and why.
    Refused {
        request: PlaybackRequest,
        refusal: Refusal,
    },
}

impl PlaybackEvent {
    /// The session the event is about.
    pub fn session(&self) -> SessionId {
        match self {
            PlaybackEvent::Opening { session }
            | PlaybackEvent::Started { session }
            | PlaybackEvent::Paused { session }
            | PlaybackEvent::Resumed { session }
            | PlaybackEvent::Seeking { session }
            | PlaybackEvent::Seeked { session }
            | PlaybackEvent::Fallback { session, .. }
            | PlaybackEvent::Media { session, .. }
            | PlaybackEvent::Decoding { session, .. }
            | PlaybackEvent::Output { session, .. }
            | PlaybackEvent::Audio { session, .. }
            | PlaybackEvent::Subtitles { session, .. }
            | PlaybackEvent::SubtitleTracks { session, .. }
            | PlaybackEvent::Progress { session, .. }
            | PlaybackEvent::Ended { session, .. } => *session,
            PlaybackEvent::Refused { request, .. } => request.session(),
        }
    }
}

/// Why a session ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum End {
    /// The file played to its end.
    Finished,
    /// A `Stop` for it.
    Stopped,
    /// An `Open` for another session.
    Replaced,
    /// The TV went to standby and the core's policy stopped the file (its default: at once).
    TvStandby,
    /// The TV switched to another source and the core's policy stopped the file (its default:
    /// once the TV has stayed there for 3 s).
    SourceLost,
    /// The TV changed (a hot-plug) and no longer takes the mode the file was shown in; the
    /// screen goes back to the new TV's UI mode.
    ModeGone,
    /// Opening or playing the file failed.
    Failed(Failure),
}

/// What failed, and the system's error number when there is one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Failure {
    pub kind: FailureKind,
    /// The system's error number behind it, if there is one: for a UI that words it as the
    /// system does (`std::io::Error::from_raw_os_error`).
    pub errno: Option<i32>,
}

/// What failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FailureKind {
    /// The file isn't there (any more).
    NotFound,
    /// The file is there but can't be read (permission, a read error, a share gone).
    Unreadable,
    /// The file is not media the player reads.
    NotMedia,
    /// The file has no video stream.
    NoVideo,
    /// The file's video is in a format (a codec) the player can't decode.
    VideoUnsupported,
    /// The display refused the file's mode (for an end: and every fallback).
    ModeRefused,
    /// The audio output failed.
    AudioSink,
    /// The video decoder failed.
    Decoder,
    /// The display failed while the file played.
    Display,
    /// No picture came in time (at the start, or after a seek).
    Stalled,
    /// The player got stuck: a thread of the file (the video decoder) didn't stop when the
    /// file ended and holds the decoder until the program restarts. The core's end for a file
    /// that ended by its end or a failure; after a `Stop` or an `Open` the session's end was
    /// told already, and the core hears it from the player only. The core's end too for a
    /// file opened after it, which the core stops. Either way the core then restarts the
    /// program a few seconds later (an exit for systemd to start it again), and refuses an
    /// `Open` meanwhile (`Refusal::NoPlayer`).
    LeftBehind,
    /// No display yet (the TV off, or not connected): nothing can play.
    NoDisplay,
    /// The player couldn't be made: nothing can play.
    NoPlayer,
    /// The box itself failed (a thread that couldn't start).
    Internal,
}

/// How a file goes on after a failure ([`PlaybackEvent::Fallback`]), which says what failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fallback {
    /// Without sound: the audio output failed ([`FailureKind::AudioSink`]).
    Silent,
    /// In the file's mode, but in SDR: the HDR output was refused
    /// ([`FailureKind::ModeRefused`]).
    Sdr,
    /// In the UI's mode, in SDR: the file's mode was refused ([`FailureKind::ModeRefused`]).
    UiMode,
}

impl Fallback {
    /// What failed, for a fallback to be taken.
    pub fn failed(self) -> FailureKind {
        match self {
            Fallback::Silent => FailureKind::AudioSink,
            Fallback::Sdr | Fallback::UiMode => FailureKind::ModeRefused,
        }
    }
}

/// Why a request wasn't carried out ([`PlaybackEvent::Refused`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Refusal {
    /// The request names a session that isn't current: ended, replaced or never opened.
    NotCurrent,
    /// An `Open` names the session that is current: a session's id is new at each `Open`.
    InUse,
    /// The player has too many requests waiting (it is busy opening or seeking); nothing was
    /// done, the session goes on. Never for a `Stop`.
    Busy,
    /// The player has stopped and takes no request (the current session, if any, has ended
    /// [`End::Failed`] with [`FailureKind::NoPlayer`]), or the program is quitting.
    NoPlayer,
    /// A track request names no track of the file of that kind.
    NoSuchTrack,
    /// A track request names a track that can't play here (its [`tracks::Playable`], or a
    /// subtitle track the core can't show).
    NotPlayable,
    /// The core never saw the request: [`crate::ui::REQUESTS`] of the UI's requests were
    /// waiting for it already (more asked at once than it takes between two passes, or a loop
    /// that isn't taking them), and the link refused it. Nothing was done, the session goes
    /// on; ask again. Not for a `Stop`: the link takes stops past the bound, one per session,
    /// up to [`crate::ui::STOPS_BEYOND`], which a UI with one session at a time never reaches
    /// ([`crate::ui::Core::ask`]). The same in every area
    /// ([`crate::settings::Refusal::Backlog`], [`crate::browse::ListErrorKind::Backlog`]).
    Backlog,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_and_events_name_their_session() {
        let s = SessionId(4);
        let requests = [
            PlaybackRequest::Open {
                session: s,
                path: PathBuf::from("/storage/videos/a.mkv"),
            },
            PlaybackRequest::Play { session: s },
            PlaybackRequest::Pause { session: s },
            PlaybackRequest::SeekBy {
                session: s,
                millis: -10_000,
            },
            PlaybackRequest::Chapter {
                session: s,
                step: ChapterStep::Next,
            },
            PlaybackRequest::Stop { session: s },
            PlaybackRequest::CycleSubtitles { session: s },
            PlaybackRequest::CycleAudio { session: s },
            PlaybackRequest::SelectAudio {
                session: s,
                track: TrackId(2),
            },
            PlaybackRequest::SelectSubtitles {
                session: s,
                track: TrackId(5),
            },
            PlaybackRequest::SetSubtitles {
                session: s,
                mode: SubtitleMode::On,
            },
            PlaybackRequest::Progress { session: s },
        ];
        assert!(requests.iter().all(|r| r.session() == s));
        let failure = Failure {
            kind: FailureKind::Unreadable,
            errno: Some(5),
        };
        let events = [
            PlaybackEvent::Opening { session: s },
            PlaybackEvent::Started { session: s },
            PlaybackEvent::Paused { session: s },
            PlaybackEvent::Resumed { session: s },
            PlaybackEvent::Seeking { session: s },
            PlaybackEvent::Seeked { session: s },
            PlaybackEvent::Fallback {
                session: s,
                fallback: Fallback::Silent,
                errno: Some(16),
            },
            PlaybackEvent::Media {
                session: s,
                media: Box::new(fake::sample_media("Film 2160p.mkv")),
            },
            PlaybackEvent::Decoding {
                session: s,
                decoding: status::Decoding::Hardware,
            },
            PlaybackEvent::Output {
                session: s,
                output: Box::new(fake::sample_output("Film 2160p.mkv")),
            },
            PlaybackEvent::Audio {
                session: s,
                audio: fake::sample_audio("Film 2160p.mkv"),
            },
            PlaybackEvent::Subtitles {
                session: s,
                subtitles: tracks::SubtitleState {
                    selection: tracks::SubtitleSelection::Off,
                    failed: None,
                    chosen_by: tracks::ChosenBy::Core,
                },
            },
            PlaybackEvent::SubtitleTracks {
                session: s,
                tracks: fake::sample_media("Film.mkv").subtitles,
            },
            PlaybackEvent::Progress {
                session: s,
                progress: status::Progress {
                    state: status::PlayState::Paused,
                    position: std::time::Duration::from_secs(61),
                    at: status::Monotonic::from_nanos(9_000_000_000),
                    advancing: false,
                    chapter: None,
                    counters: status::Counters::default(),
                    av_offset_micros: -800,
                },
            },
            PlaybackEvent::Ended {
                session: s,
                end: End::Failed(failure),
            },
            PlaybackEvent::Refused {
                request: PlaybackRequest::Play { session: s },
                refusal: Refusal::NotCurrent,
            },
        ];
        assert!(events.iter().all(|e| e.session() == s));
        assert_eq!(Fallback::Silent.failed(), FailureKind::AudioSink);
        assert_eq!(Fallback::UiMode.failed(), FailureKind::ModeRefused);
    }
}
