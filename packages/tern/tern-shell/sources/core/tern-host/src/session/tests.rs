// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The session table's rules, with the player's events given by hand: refusals, the
//! sessions an event is about, each end, each failure. The loop and the real player are
//! `shell::tests`'.

use std::path::PathBuf;

use tern_api::playback::{self as api_playback, ChapterStep, FailureKind, Fallback};
use tern_core::status::{self, Failure};

use super::*;

const A: SessionId = SessionId(1);
const B: SessionId = SessionId(2);
const C: SessionId = SessionId(3);

fn open(session: SessionId) -> PlaybackRequest {
    PlaybackRequest::Open {
        session,
        path: PathBuf::from("/media/videos/a.mkv"),
    }
}

fn ended(session: SessionId, end: End) -> PlaybackEvent {
    PlaybackEvent::Ended { session, end }
}

/// Every request but an open, for `session`.
fn others(session: SessionId) -> [PlaybackRequest; 7] {
    [
        PlaybackRequest::Play { session },
        PlaybackRequest::Pause { session },
        PlaybackRequest::SeekBy {
            session,
            millis: -10_000,
        },
        PlaybackRequest::Chapter {
            session,
            step: ChapterStep::Previous,
        },
        PlaybackRequest::Stop { session },
        PlaybackRequest::CycleSubtitles { session },
        PlaybackRequest::CycleAudio { session },
    ]
}

/// The table with `session` opened by the player, which has begun it and started it.
fn playing(session: SessionId) -> Sessions {
    let mut s = Sessions::new();
    s.opened(session, true);
    s.player(&PlayerEvent::Opening);
    s.player(&PlayerEvent::Started);
    s
}

#[test]
fn a_request_for_any_session_but_the_current_one_is_refused() {
    let mut s = Sessions::new();
    // never opened
    for r in others(A) {
        assert_eq!(s.admit(&r), Err(Refusal::NotCurrent), "{r:?}");
    }
    assert_eq!(s.admit(&open(A)), Ok(()));
    s.opened(A, true);
    // the current one: every request, while it opens too; its own open again: in use
    for r in others(A) {
        assert_eq!(s.admit(&r), Ok(()), "{r:?}");
    }
    assert_eq!(s.admit(&open(A)), Err(Refusal::InUse));
    // replaced
    s.opened(B, true);
    for r in others(A) {
        assert_eq!(s.admit(&r), Err(Refusal::NotCurrent), "{r:?}");
    }
    // ended: its id may be opened again, as a new session
    s.end(End::Stopped);
    for r in others(B) {
        assert_eq!(s.admit(&r), Err(Refusal::NotCurrent), "{r:?}");
    }
    assert_eq!(s.admit(&open(B)), Ok(()));
}

#[test]
fn an_open_replaces_the_current_session_with_its_end_first() {
    let mut s = Sessions::new();
    assert_eq!(s.opened(A, true), [PlaybackEvent::Opening { session: A }]);
    assert_eq!(
        s.opened(B, true),
        [
            ended(A, End::Replaced),
            PlaybackEvent::Opening { session: B }
        ]
    );
    assert_eq!(s.current(), Some(B));
    // the player began A, then B: A's events go nowhere, B's are B's
    assert!(s.player(&PlayerEvent::Opening).is_empty());
    assert!(s.player(&PlayerEvent::Started).is_empty(), "A's start");
    assert!(s.player(&PlayerEvent::Opening).is_empty());
    assert_eq!(
        s.player(&PlayerEvent::Started),
        [PlaybackEvent::Started { session: B }]
    );
    assert!(s.playing());
}

#[test]
fn a_stop_ends_the_session_at_once_and_its_late_news_goes_nowhere() {
    let mut s = Sessions::new();
    s.opened(A, true);
    // the stop comes before the player has begun the file
    assert_eq!(s.end(End::Stopped), [ended(A, End::Stopped)]);
    assert_eq!(s.current(), None);
    assert!(s.end(End::Stopped).is_empty(), "ended once");
    for e in [
        PlayerEvent::Opening,
        PlayerEvent::Started,
        PlayerEvent::Resumed,
        PlayerEvent::Stopped,
    ] {
        assert!(s.player(&e).is_empty(), "{e:?}");
    }
    // the next session's news is its own
    s.opened(B, true);
    s.player(&PlayerEvent::Opening);
    assert_eq!(
        s.player(&PlayerEvent::Started),
        [PlaybackEvent::Started { session: B }]
    );
}

#[test]
fn the_player_s_events_become_the_session_s() {
    let mut s = playing(A);
    let aac = Failure::new(status::FailureKind::AudioSink, Some(16), "busy");
    let cases: [(PlayerEvent, Vec<PlaybackEvent>); 9] = [
        (
            PlayerEvent::Paused,
            vec![PlaybackEvent::Paused { session: A }],
        ),
        (
            PlayerEvent::Resumed,
            vec![PlaybackEvent::Resumed { session: A }],
        ),
        (
            PlayerEvent::Seeking,
            vec![PlaybackEvent::Seeking { session: A }],
        ),
        (
            PlayerEvent::Seeked,
            vec![PlaybackEvent::Seeked { session: A }],
        ),
        (
            PlayerEvent::Fallback(aac, status::Fallback::Silent),
            vec![PlaybackEvent::Fallback {
                session: A,
                fallback: Fallback::Silent,
                errno: Some(16),
            }],
        ),
        // the core's own: no session event
        (PlayerEvent::ModeChanged, vec![]),
        (PlayerEvent::Stopped, vec![]),
        (
            PlayerEvent::Started,
            vec![PlaybackEvent::Started { session: A }],
        ),
        (PlayerEvent::Ended, vec![ended(A, End::Finished)]),
    ];
    for (e, want) in cases {
        assert_eq!(s.player(&e), want, "{e:?}");
    }
    assert_eq!(s.current(), None, "finished");
    assert!(s.player(&PlayerEvent::Ended).is_empty(), "ended once");
}

#[test]
fn pausing_and_resuming_say_whether_the_file_plays() {
    let mut s = Sessions::new();
    s.opened(A, true);
    s.player(&PlayerEvent::Opening);
    assert!(!s.playing(), "opening");
    s.player(&PlayerEvent::Started);
    assert!(s.playing());
    s.player(&PlayerEvent::Paused);
    assert!(!s.playing());
    s.player(&PlayerEvent::Resumed);
    assert!(s.playing());
    s.end(End::Stopped);
    assert!(!s.playing());
}

#[test]
fn each_failure_ends_the_session_with_its_kind_and_number() {
    let kinds = [
        (status::FailureKind::NotFound, FailureKind::NotFound),
        (status::FailureKind::Unreadable, FailureKind::Unreadable),
        (status::FailureKind::NotMedia, FailureKind::NotMedia),
        (status::FailureKind::NoVideo, FailureKind::NoVideo),
        (
            status::FailureKind::VideoUnsupported,
            FailureKind::VideoUnsupported,
        ),
        (status::FailureKind::ModeRefused, FailureKind::ModeRefused),
        (status::FailureKind::AudioSink, FailureKind::AudioSink),
        (status::FailureKind::Decoder, FailureKind::Decoder),
        (status::FailureKind::Display, FailureKind::Display),
        (status::FailureKind::Stalled, FailureKind::Stalled),
        (status::FailureKind::NoDisplay, FailureKind::NoDisplay),
        (status::FailureKind::NoPlayer, FailureKind::NoPlayer),
        (status::FailureKind::Internal, FailureKind::Internal),
    ];
    for (i, (core, kind)) in kinds.into_iter().enumerate() {
        let errno = (i % 2 == 0).then_some(i as i32 + 1);
        // failing while it opens, and once it plays
        for started in [false, true] {
            let mut s = Sessions::new();
            s.opened(A, true);
            s.player(&PlayerEvent::Opening);
            if started {
                s.player(&PlayerEvent::Started);
            }
            let failed = PlayerEvent::Failed(Failure::new(core, errno, "the player's words"));
            assert_eq!(
                s.player(&failed),
                [ended(A, End::Failed(api_playback::Failure { kind, errno }))],
                "{core:?}"
            );
            assert_eq!(s.current(), None);
        }
    }
}

#[test]
fn the_core_s_own_ends_name_their_cause() {
    for end in [
        End::Stopped,
        End::TvStandby,
        End::SourceLost,
        End::ModeGone,
        End::Failed(api_playback::Failure {
            kind: FailureKind::NoDisplay,
            errno: None,
        }),
    ] {
        let mut s = playing(A);
        assert_eq!(s.end(end), [ended(A, end)]);
        assert!(s.player(&PlayerEvent::Stopped).is_empty());
    }
}

#[test]
fn a_stand_in_s_open_is_not_waited_for() {
    let mut s = Sessions::new();
    // no player: the open is told and failed at once; the player never begins it
    s.opened(A, false);
    s.end(End::Failed(api_playback::Failure {
        kind: FailureKind::NoDisplay,
        errno: None,
    }));
    // the real player's first file is the next session's
    s.opened(B, true);
    s.player(&PlayerEvent::Opening);
    assert_eq!(
        s.player(&PlayerEvent::Started),
        [PlaybackEvent::Started { session: B }]
    );
}

#[test]
fn opens_the_player_takes_are_matched_in_order() {
    let mut s = Sessions::new();
    s.opened(A, true);
    s.opened(B, true);
    s.opened(C, true);
    // the player gets to them one after the other: only C's news is told
    for _ in 0..2 {
        s.player(&PlayerEvent::Opening);
        assert!(s.player(&PlayerEvent::Started).is_empty());
        assert!(s.player(&PlayerEvent::Ended).is_empty());
    }
    s.player(&PlayerEvent::Opening);
    assert_eq!(
        s.player(&PlayerEvent::Started),
        [PlaybackEvent::Started { session: C }]
    );
    // an Opening the table didn't expect (none taken) is about no session
    s.player(&PlayerEvent::Opening);
    assert!(s.player(&PlayerEvent::Paused).is_empty());
}

/// The user's word (2026-12-14): the TV's standby and another source each stop the file.
#[test]
fn the_tv_policies_default_to_the_box_s() {
    let p = TvPolicy::default();
    assert_eq!(p.standby, OnTv::Stop, "standby stops");
    assert_eq!(p.source_lost, OnTv::Stop, "another source stops");
}

/// A UI may mint an ended session's id again: the old file's late news isn't taken for the
/// new session of the same id (the table matches the player's reports by its own count of
/// opens).
#[test]
fn a_reused_id_takes_none_of_the_old_file_s_news() {
    let mut s = Sessions::new();
    s.opened(A, true);
    assert_eq!(s.end(End::Stopped), [ended(A, End::Stopped)]);
    assert_eq!(s.admit(&open(A)), Ok(()), "ended: the id may come again");
    assert_eq!(s.opened(A, true), [PlaybackEvent::Opening { session: A }]);
    // the player gets to the old open now: its news goes nowhere
    s.player(&PlayerEvent::Opening);
    assert!(s.player(&PlayerEvent::Started).is_empty());
    let failed = PlayerEvent::Failed(Failure::new(status::FailureKind::Decoder, None, "old"));
    assert!(s.player(&failed).is_empty());
    assert_eq!(s.current(), Some(A), "the new session goes on");
    assert!(!s.playing());
    // then the new open's
    s.player(&PlayerEvent::Opening);
    assert_eq!(
        s.player(&PlayerEvent::Started),
        [PlaybackEvent::Started { session: A }]
    );
    assert!(s.playing());
}
