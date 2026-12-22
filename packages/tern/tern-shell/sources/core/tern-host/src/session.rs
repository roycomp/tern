// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The playback sessions: the core's table of them (the rules are `tern_api::playback`'s
//! comment, and docs/tern-shell/architecture.md, "Sessions"). A UI mints a session's id with
//! its `Open`; this table decides which session is current, refuses a request for any other,
//! ends sessions (an `Open` replacing one, a `Stop`, the core's policies) and says which
//! session each of the player's events is about.
//!
//! The player reports in order: each `open` it takes gives an `Opening` before any other
//! event about that file, and nothing about the file before it comes after. So the k-th
//! `Opening` is about the k-th open the player took, and every event until the next is about
//! that file. The table numbers the opens it gives the player (not by the UI's id, which a
//! UI may mint again once its session has ended) and tells an event only while its open is
//! the current session's. An event about a session that has ended (a stopped file still
//! opening, a replaced one) goes nowhere: after a session's end, nothing names it.
//!
//! Plain data, no player, no clock: the loop (`shell`) gives the player its commands and this
//! table what the player took and said.

use std::collections::VecDeque;

use tern_api::playback::status::{Decoding, Output, PlayState};
use tern_api::playback::tracks::{AudioState, SubtitleState};
use tern_api::playback::{End, PlaybackEvent, PlaybackRequest, Refusal, SessionId};
use tern_core::status::PlayerEvent;

use crate::api;

/// What the core does with the current file when the TV does something (the box follows the
/// TV, and never turns it on or takes its input).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OnTv {
    /// Nothing: the file goes on.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "no setting or UI chooses it yet (ADR-0011, point 6)"
        )
    )]
    Nothing,
    /// A playing file pauses.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "no setting or UI chooses it yet (ADR-0011, point 6)"
        )
    )]
    Pause,
    /// The file stops: its session ends for the TV's reason.
    Stop,
}

/// The core's TV policies. Its defaults are the box's (the user's word, 2026-12-14): the TV's
/// standby stops the current file at once, and so does the TV switching to another source,
/// once it has stayed there for `shell::SOURCE_SETTLE`. The stop closes the HDMI audio, kept
/// alive or not. Under a policy that leaves a file paused at a standby (by its pause, or by
/// the person before), the standby also gives up the HDMI audio kept alive through the pause
/// (`Shell::on_tv`). No UI sets them yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TvPolicy {
    pub(crate) standby: OnTv,
    pub(crate) source_lost: OnTv,
}

impl Default for TvPolicy {
    fn default() -> TvPolicy {
        TvPolicy {
            standby: OnTv::Stop,
            source_lost: OnTv::Stop,
        }
    }
}

/// Where the current session stands, as the player's events said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Opening,
    Playing,
    Paused,
}

#[derive(Clone, Copy, Debug)]
struct Current {
    session: SessionId,
    /// Its open's number ([`Sessions::opens`]).
    open: u64,
    phase: Phase,
}

/// What the current session's file was told as (ADR-0011's step 9): what the file is once,
/// the rest again at each change.
#[derive(Debug, Default)]
pub(crate) struct Told {
    pub(crate) media: bool,
    pub(crate) decoding: Option<Decoding>,
    pub(crate) output: Option<Output>,
    pub(crate) audio: Option<AudioState>,
    pub(crate) subtitles: Option<SubtitleState>,
    /// The subtitle tracks told: a file's own never change, one got online adds one.
    pub(crate) subtitle_tracks: usize,
}

/// The table: see the module's comment.
#[derive(Debug, Default)]
pub(crate) struct Sessions {
    /// What the file of the open `told.0` was told as.
    told: (u64, Told),
    /// The track requests the player took and hasn't answered yet, oldest first, each with
    /// its open: the player answers them in order.
    tracks: VecDeque<(u64, PlaybackRequest)>,
    current: Option<Current>,
    /// The opens counted so far: each session's open has its own number.
    opens: u64,
    /// The opens the player took and hasn't begun yet, oldest first.
    taken: VecDeque<u64>,
    /// The open the player's events are about now: the one it began last.
    on_player: Option<u64>,
}

impl Sessions {
    pub(crate) fn new() -> Sessions {
        Sessions::default()
    }

    /// The session current now, if any.
    pub(crate) fn current(&self) -> Option<SessionId> {
        self.current.map(|c| c.session)
    }

    /// Whether the player's status is about the current session's file: the player has
    /// begun its open.
    pub(crate) fn theirs(&self) -> bool {
        self.current.is_some_and(|c| Some(c.open) == self.on_player)
    }

    /// What the current session's file was told as, while the player's status is about it.
    pub(crate) fn told(&mut self) -> Option<(SessionId, &mut Told)> {
        let c = self.current.filter(|c| Some(c.open) == self.on_player)?;
        if self.told.0 != c.open {
            self.told = (c.open, Told::default());
        }
        Some((c.session, &mut self.told.1))
    }

    /// Where the current session stands, as its progress says.
    pub(crate) fn state(&self) -> Option<PlayState> {
        self.current.map(|c| match c.phase {
            Phase::Opening => PlayState::Opening,
            Phase::Playing => PlayState::Playing,
            Phase::Paused => PlayState::Paused,
        })
    }

    /// The player took a track request for the current session.
    pub(crate) fn track_taken(&mut self, r: PlaybackRequest) {
        if let Some(open) = self.current_open() {
            self.tracks.push_back((open, r));
        }
    }

    /// The player answered its oldest track request: the request, if its session is still
    /// current (else the answer is no one's).
    pub(crate) fn track_answered(&mut self) -> Option<PlaybackRequest> {
        let (open, r) = self.tracks.pop_front()?;
        (Some(open) == self.current_open()).then_some(r)
    }

    /// Whether the player has an audio track request, and a subtitles one, of the current
    /// session's still to answer: its answer will tell that state, so nothing tells it before.
    pub(crate) fn tracks_waiting(&self) -> (bool, bool) {
        let open = self.current_open();
        let mut out = (false, false);
        for (o, r) in &self.tracks {
            if Some(*o) != open {
                continue;
            }
            match r {
                PlaybackRequest::CycleAudio { .. } | PlaybackRequest::SelectAudio { .. } => {
                    out.0 = true;
                }
                PlaybackRequest::CycleSubtitles { .. }
                | PlaybackRequest::SelectSubtitles { .. }
                | PlaybackRequest::SetSubtitles { .. } => out.1 = true,
                PlaybackRequest::Open { .. }
                | PlaybackRequest::Play { .. }
                | PlaybackRequest::Pause { .. }
                | PlaybackRequest::SeekBy { .. }
                | PlaybackRequest::Chapter { .. }
                | PlaybackRequest::Stop { .. }
                | PlaybackRequest::Progress { .. } => {}
            }
        }
        out
    }

    /// The player is gone: no track request will be answered.
    pub(crate) fn player_gone(&mut self) {
        self.tracks.clear();
    }

    /// The current session's open, by the table's own count: what the core's pending
    /// commands are keyed by, so a reused id is a different open.
    pub(crate) fn current_open(&self) -> Option<u64> {
        self.current.map(|c| c.open)
    }

    /// Whether the current session's file plays (started and not paused).
    pub(crate) fn playing(&self) -> bool {
        self.current.is_some_and(|c| c.phase == Phase::Playing)
    }

    /// Whether `r` may go to the player: an `Open` names a session that isn't current, any
    /// other request the current one.
    pub(crate) fn admit(&self, r: &PlaybackRequest) -> Result<(), Refusal> {
        let session = r.session();
        let current = self.current();
        match r {
            PlaybackRequest::Open { .. } if current == Some(session) => Err(Refusal::InUse),
            PlaybackRequest::Open { .. } => Ok(()),
            PlaybackRequest::Play { .. }
            | PlaybackRequest::Pause { .. }
            | PlaybackRequest::SeekBy { .. }
            | PlaybackRequest::Chapter { .. }
            | PlaybackRequest::Stop { .. }
            | PlaybackRequest::CycleSubtitles { .. }
            | PlaybackRequest::CycleAudio { .. }
            | PlaybackRequest::SelectAudio { .. }
            | PlaybackRequest::SelectSubtitles { .. }
            | PlaybackRequest::SetSubtitles { .. }
            | PlaybackRequest::Progress { .. } => {
                if current == Some(session) {
                    Ok(())
                } else {
                    Err(Refusal::NotCurrent)
                }
            }
        }
    }

    /// An `Open` for `session` was taken (by the player, `by_player`; else by the stand-in,
    /// which fails it at once and sends no event): the session before it is replaced, this
    /// one current and opening.
    pub(crate) fn opened(&mut self, session: SessionId, by_player: bool) -> Vec<PlaybackEvent> {
        let mut out = self.end(End::Replaced);
        self.opens += 1;
        let open = self.opens;
        self.current = Some(Current {
            session,
            open,
            phase: Phase::Opening,
        });
        if by_player {
            self.taken.push_back(open);
        }
        out.push(PlaybackEvent::Opening { session });
        out
    }

    /// The current session ends for `end` (the core's reason: a stop, a policy, the
    /// stand-in's failure); nothing when none is current.
    pub(crate) fn end(&mut self, end: End) -> Vec<PlaybackEvent> {
        match self.current.take() {
            Some(c) => vec![PlaybackEvent::Ended {
                session: c.session,
                end,
            }],
            None => Vec::new(),
        }
    }

    /// One of the player's events, as the API's events about its session: none for one about
    /// a session that is over, nor for what only the core uses (a mode change, a stop done).
    pub(crate) fn player(&mut self, e: &PlayerEvent) -> Vec<PlaybackEvent> {
        if let PlayerEvent::Opening = e {
            self.on_player = self.taken.pop_front();
            return Vec::new();
        }
        let Some(current) = self
            .current
            .as_mut()
            .filter(|c| Some(c.open) == self.on_player)
        else {
            return Vec::new();
        };
        let session = current.session;
        match e {
            PlayerEvent::Started => {
                current.phase = Phase::Playing;
                vec![PlaybackEvent::Started { session }]
            }
            PlayerEvent::Paused => {
                current.phase = Phase::Paused;
                vec![PlaybackEvent::Paused { session }]
            }
            PlayerEvent::Resumed => {
                current.phase = Phase::Playing;
                vec![PlaybackEvent::Resumed { session }]
            }
            PlayerEvent::Seeking => vec![PlaybackEvent::Seeking { session }],
            PlayerEvent::Seeked => vec![PlaybackEvent::Seeked { session }],
            PlayerEvent::Fallback(failure, fallback) => vec![PlaybackEvent::Fallback {
                session,
                fallback: api::fallback(*fallback),
                errno: failure.errno,
            }],
            PlayerEvent::Ended => self.end(End::Finished),
            PlayerEvent::Failed(failure) => self.end(End::Failed(api::failure(failure))),
            // the core's own: the screen redraws for a mode change; a stop's end was told
            // when it was asked
            PlayerEvent::Opening | PlayerEvent::ModeChanged | PlayerEvent::Stopped => Vec::new(),
            // a thread of the last file left behind: the file's end follows from the player,
            // and the core's reaction (a restart) is the loop's (`Shell::left_behind`)
            PlayerEvent::LeftBehind => Vec::new(),
            // the status changed, a track request was answered: the core tells what they
            // changed from the status (`Shell::facts`)
            PlayerEvent::Changed | PlayerEvent::TrackDone(_) | PlayerEvent::SubtitleAdded(_) => {
                Vec::new()
            }
        }
    }
}

#[cfg(test)]
mod tests;
