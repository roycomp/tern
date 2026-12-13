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

use tern_api::playback::{End, PlaybackEvent, PlaybackRequest, Refusal, SessionId};
use tern_core::status::PlayerEvent;

use crate::api;

/// What the core does with a playing file when the TV does something (ADR-0007: the box
/// follows the TV, and never turns it on or takes its input).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OnTv {
    /// Nothing: the file goes on.
    Nothing,
    /// A playing file pauses.
    Pause,
    /// The file stops: its session ends for the TV's reason.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "no setting or UI chooses it yet (ADR-0011, point 6)"
        )
    )]
    Stop,
}

/// The core's TV policies. Its defaults are the box's: the TV's standby pauses (ADR-0007:
/// "The TV's Standby pauses playback at once"), the TV switching to another source does
/// nothing. No UI sets them yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TvPolicy {
    pub(crate) standby: OnTv,
    pub(crate) source_lost: OnTv,
}

impl Default for TvPolicy {
    fn default() -> TvPolicy {
        TvPolicy {
            standby: OnTv::Pause,
            source_lost: OnTv::Nothing,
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

/// The table: see the module's comment.
#[derive(Debug, Default)]
pub(crate) struct Sessions {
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
            // placeholder until the core reports the status typed (ADR-0011's step 9)
            PlayerEvent::Changed | PlayerEvent::TrackDone(_) => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests;
