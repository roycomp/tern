// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The core's playback sessions as a UI's tests see them: the session rules (the module
//! above), with the player played by the test. A request is answered as the core answers it
//! (`Opening`, a replaced session's end, a stop's end, a refusal at once; what the player does
//! once it has the file); the test says what the player did: the file opened
//! ([`FakeSessions::started`]), played to its end ([`FakeSessions::finished`]), failed
//! ([`FakeSessions::failed`]) or went on without something ([`FakeSessions::fallback`]); and
//! what the core's policies meet: the TV's standby ([`FakeSessions::tv_standby`], which pauses
//! a playing file, the core's default) and a TV that no longer takes the file's mode
//! ([`FakeSessions::mode_gone`]). `tern-host`'s tests hold it to the core: the same requests
//! and the same player give the same events.
//!
//! Its one simplification: the player is never busy and never gone, so it refuses only
//! [`Refusal::NotCurrent`] and [`Refusal::InUse`] (and a `Stop`, which the core keeps until a
//! busy player takes it, ends the session at once); and it answers a request at once where
//! the core's player answers it when it gets to it (the same events, in the same order).

use super::{End, Failure, Fallback, PlaybackEvent, PlaybackRequest, Refusal, SessionId};

/// Where the current session stands, as its events said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Opening,
    Playing,
    Paused,
}

#[derive(Clone, Debug)]
struct Current {
    session: SessionId,
    phase: Phase,
    /// Requests asked while the file opened, carried out once it has.
    waiting: Vec<PlaybackRequest>,
}

/// The sessions, by the core's rules: see the module's comment.
#[derive(Clone, Debug, Default)]
pub struct FakeSessions {
    current: Option<Current>,
}

impl FakeSessions {
    pub fn new() -> FakeSessions {
        FakeSessions::default()
    }

    /// The session current now, if any.
    pub fn current(&self) -> Option<SessionId> {
        self.current.as_ref().map(|c| c.session)
    }

    /// Whether the current session plays (started, not paused).
    pub fn playing(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|c| c.phase == Phase::Playing)
    }

    /// A UI's request, answered as the core answers it.
    pub fn request(&mut self, r: &PlaybackRequest) -> Vec<PlaybackEvent> {
        let session = r.session();
        let refused = |refusal| {
            vec![PlaybackEvent::Refused {
                request: r.clone(),
                refusal,
            }]
        };
        match r {
            PlaybackRequest::Open { .. } => {
                if self.current() == Some(session) {
                    return refused(Refusal::InUse);
                }
                let mut out = self.end(End::Replaced);
                self.current = Some(Current {
                    session,
                    phase: Phase::Opening,
                    waiting: Vec::new(),
                });
                out.push(PlaybackEvent::Opening { session });
                out
            }
            PlaybackRequest::Play { .. }
            | PlaybackRequest::Pause { .. }
            | PlaybackRequest::SeekBy { .. }
            | PlaybackRequest::Chapter { .. }
            | PlaybackRequest::Stop { .. }
            | PlaybackRequest::CycleSubtitles { .. }
            | PlaybackRequest::CycleAudio { .. } => {
                let Some(current) = self.current.as_mut().filter(|c| c.session == session) else {
                    return refused(Refusal::NotCurrent);
                };
                if let PlaybackRequest::Stop { .. } = r {
                    return self.end(End::Stopped);
                }
                if current.phase == Phase::Opening {
                    current.waiting.push(r.clone());
                    return Vec::new();
                }
                self.carry_out(r)
            }
        }
    }

    /// What the player does with a request for the current session, which has started.
    fn carry_out(&mut self, r: &PlaybackRequest) -> Vec<PlaybackEvent> {
        let Some(current) = self.current.as_mut() else {
            return Vec::new();
        };
        let session = current.session;
        match r {
            PlaybackRequest::Play { .. } => {
                current.phase = Phase::Playing;
                vec![PlaybackEvent::Resumed { session }]
            }
            PlaybackRequest::Pause { .. } => {
                current.phase = Phase::Paused;
                vec![PlaybackEvent::Paused { session }]
            }
            PlaybackRequest::SeekBy { .. } | PlaybackRequest::Chapter { .. } => vec![
                PlaybackEvent::Seeking { session },
                PlaybackEvent::Seeked { session },
            ],
            // what they choose shows in the player's status
            PlaybackRequest::CycleSubtitles { .. } | PlaybackRequest::CycleAudio { .. } => {
                Vec::new()
            }
            // not carried out here: an open is a session's start, a stop its end
            PlaybackRequest::Open { .. } | PlaybackRequest::Stop { .. } => Vec::new(),
        }
    }

    /// The player has opened the current file: it plays, then carries out what was asked
    /// meanwhile, in order. Nothing when no file is opening.
    pub fn started(&mut self) -> Vec<PlaybackEvent> {
        let Some(current) = self.current.as_mut().filter(|c| c.phase == Phase::Opening) else {
            return Vec::new();
        };
        current.phase = Phase::Playing;
        let waiting = std::mem::take(&mut current.waiting);
        let mut out = vec![PlaybackEvent::Started {
            session: current.session,
        }];
        for r in &waiting {
            out.extend(self.carry_out(r));
        }
        out
    }

    /// The current file played to its end.
    pub fn finished(&mut self) -> Vec<PlaybackEvent> {
        self.end(End::Finished)
    }

    /// Opening or playing the current file failed.
    pub fn failed(&mut self, failure: Failure) -> Vec<PlaybackEvent> {
        self.end(End::Failed(failure))
    }

    /// Something failed and the current file goes on without it.
    pub fn fallback(&mut self, fallback: Fallback, errno: Option<i32>) -> Vec<PlaybackEvent> {
        match self.current() {
            Some(session) => vec![PlaybackEvent::Fallback {
                session,
                fallback,
                errno,
            }],
            None => Vec::new(),
        }
    }

    /// The TV went to standby: the core's policy pauses a file that plays.
    pub fn tv_standby(&mut self) -> Vec<PlaybackEvent> {
        if !self.playing() {
            return Vec::new();
        }
        match self.current() {
            Some(session) => self.carry_out(&PlaybackRequest::Pause { session }),
            None => Vec::new(),
        }
    }

    /// The TV no longer takes the file's mode: the core stops it.
    pub fn mode_gone(&mut self) -> Vec<PlaybackEvent> {
        self.end(End::ModeGone)
    }

    /// The current session ends for `end`; nothing when none is current.
    fn end(&mut self, end: End) -> Vec<PlaybackEvent> {
        match self.current.take() {
            Some(c) => vec![PlaybackEvent::Ended {
                session: c.session,
                end,
            }],
            None => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::ChapterStep;
    use std::path::PathBuf;

    fn open(session: u64) -> PlaybackRequest {
        PlaybackRequest::Open {
            session: SessionId(session),
            path: PathBuf::from("/storage/videos/a.mkv"),
        }
    }

    #[test]
    fn a_session_opens_plays_and_ends_once() {
        let s = SessionId(1);
        let mut f = FakeSessions::new();
        assert_eq!(f.request(&open(1)), [PlaybackEvent::Opening { session: s }]);
        // asked while opening: carried out once the file plays, in order
        assert!(f.request(&PlaybackRequest::Play { session: s }).is_empty());
        let seek = PlaybackRequest::SeekBy {
            session: s,
            millis: 10_000,
        };
        assert!(f.request(&seek).is_empty());
        assert_eq!(
            f.started(),
            [
                PlaybackEvent::Started { session: s },
                PlaybackEvent::Resumed { session: s },
                PlaybackEvent::Seeking { session: s },
                PlaybackEvent::Seeked { session: s },
            ]
        );
        assert!(f.started().is_empty(), "started once");
        let chapter = PlaybackRequest::Chapter {
            session: s,
            step: ChapterStep::Next,
        };
        assert_eq!(f.request(&chapter).len(), 2);
        assert_eq!(
            f.tv_standby(),
            [PlaybackEvent::Paused { session: s }],
            "the core's policy pauses"
        );
        assert!(f.tv_standby().is_empty(), "paused already");
        assert_eq!(
            f.finished(),
            [PlaybackEvent::Ended {
                session: s,
                end: End::Finished
            }]
        );
        // after its end, nothing names it; a request for it is refused
        assert!(f.finished().is_empty());
        assert_eq!(
            f.request(&PlaybackRequest::Pause { session: s }),
            [PlaybackEvent::Refused {
                request: PlaybackRequest::Pause { session: s },
                refusal: Refusal::NotCurrent
            }]
        );
    }

    #[test]
    fn an_open_replaces_and_a_stop_ends_at_once() {
        let (a, b) = (SessionId(1), SessionId(2));
        let mut f = FakeSessions::new();
        f.request(&open(1));
        assert_eq!(
            f.request(&open(1)),
            [PlaybackEvent::Refused {
                request: open(1),
                refusal: Refusal::InUse
            }]
        );
        assert_eq!(
            f.request(&open(2)),
            [
                PlaybackEvent::Ended {
                    session: a,
                    end: End::Replaced
                },
                PlaybackEvent::Opening { session: b },
            ]
        );
        // a stop while opening ends it at once; what waited is dropped with it
        f.request(&PlaybackRequest::Play { session: b });
        assert_eq!(
            f.request(&PlaybackRequest::Stop { session: b }),
            [PlaybackEvent::Ended {
                session: b,
                end: End::Stopped
            }]
        );
        assert!(f.started().is_empty());
        assert!(f.fallback(Fallback::Silent, Some(5)).is_empty());
        assert!(f.mode_gone().is_empty());
    }
}
