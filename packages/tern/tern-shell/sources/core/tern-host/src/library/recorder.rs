// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! When the core records where a file stopped (`tern_api::library`'s comment): the rules as a
//! state machine over the session the loop tells it of, with no clock, store or player of its
//! own. The loop gives it the session's file when it opens, the player's position as it
//! reads it, and the session's events; it answers with what to record ([`Save`]), which the
//! library's worker writes.
//!
//! - Nothing before the file has started, nor while the seek to an item's resume point is on
//!   its way (the position then is the file's start, which would wipe the point).
//! - At a pause, at the session's end (the position last read: the loop reads it again just
//!   before it stops or replaces a file), and every [`SAVE_EVERY`] while it plays; a file
//!   replaced by another is recorded as the other begins ([`Recorder::begin`]).
//! - What is recorded: [`Recording::at`] (a position in the first minute takes a resume point
//!   away only at a stop the user asked).
//! - Played to its end, or past the watched mark ([`Recording::of`]), or an episode into its
//!   end credits ([`Recorder::credits`]), whichever comes first: watched, once; nothing more
//!   for the session after that. So an episode left in its credits for the next one is
//!   watched.

use std::path::PathBuf;
use std::time::Duration;

use tern_api::library::{ItemId, Recording, SAVE_EVERY};
use tern_api::playback::{End, PlaybackEvent, SessionId};

/// What to record for a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Save {
    pub(crate) path: PathBuf,
    /// The library item it was played as, if it was.
    pub(crate) item: Option<ItemId>,
    pub(crate) recording: Recording,
    /// The file's length, when the player knows it.
    pub(crate) duration: Option<Duration>,
    /// The session's first record: the file goes to the front of the resume row.
    pub(crate) first: bool,
}

#[derive(Clone, Debug)]
struct Track {
    session: SessionId,
    path: PathBuf,
    item: Option<ItemId>,
    started: bool,
    /// The core's seek to the resume point is on its way.
    seeking: bool,
    position: Option<Duration>,
    duration: Option<Duration>,
    /// Where an episode's end credits start, once known.
    credits: Option<Duration>,
    playing: bool,
    /// The loop's clock at the last record (or the start, or a resume).
    since: Duration,
    saved: bool,
    watched: bool,
}

/// The session being recorded, if any.
#[derive(Debug, Default)]
pub(crate) struct Recorder {
    track: Option<Track>,
}

impl Recorder {
    /// A session opened `path` (as `item`, through the library), at the loop's `now`; the
    /// record of the session it replaces, if one is to be made (its position read just before
    /// the open): that session's `Ended` reaches the recorder only after this one began.
    pub(crate) fn begin(
        &mut self,
        session: SessionId,
        path: PathBuf,
        item: Option<ItemId>,
        now: Duration,
    ) -> Option<Save> {
        let other = self.track.as_ref().is_some_and(|t| t.session != session);
        let replaced = if other {
            self.save(Some(End::Replaced), now)
        } else {
            None
        };
        self.track = Some(Track {
            session,
            path,
            item,
            started: false,
            seeking: false,
            position: None,
            duration: None,
            credits: None,
            playing: false,
            since: Duration::ZERO,
            saved: false,
            watched: false,
        });
        replaced
    }

    /// The core asked the player to seek to the item's resume point.
    pub(crate) fn seeking(&mut self, session: SessionId) {
        if let Some(t) = self.track.as_mut().filter(|t| t.session == session) {
            t.seeking = true;
        }
    }

    /// Where the end credits of the episode `session` plays start: from there on it is
    /// watched.
    pub(crate) fn credits(&mut self, session: SessionId, at: Duration) {
        if let Some(t) = self.track.as_mut().filter(|t| t.session == session) {
            t.credits = Some(at);
        }
    }

    /// The player's position and the file's length (zero: unknown), read now for `session`.
    pub(crate) fn observe(&mut self, session: SessionId, position: Duration, duration: Duration) {
        if let Some(t) = self.track.as_mut().filter(|t| t.session == session) {
            if t.started && !t.seeking {
                t.position = Some(position);
            }
            if !duration.is_zero() {
                t.duration = Some(duration);
            }
        }
    }

    /// A session's event, at the loop's `now`: what to record, if anything.
    pub(crate) fn event(&mut self, e: &PlaybackEvent, now: Duration) -> Option<Save> {
        let t = self.track.as_mut().filter(|t| t.session == e.session())?;
        match e {
            PlaybackEvent::Started { .. } => {
                t.started = true;
                t.playing = true;
                t.since = now;
                None
            }
            PlaybackEvent::Resumed { .. } => {
                t.playing = true;
                t.since = now;
                None
            }
            PlaybackEvent::Seeked { .. } => {
                t.seeking = false;
                None
            }
            PlaybackEvent::Paused { .. } => {
                t.playing = false;
                self.save(None, now)
            }
            PlaybackEvent::Ended { end, .. } => {
                let save = self.save(Some(*end), now);
                self.track = None;
                save
            }
            PlaybackEvent::Opening { .. }
            | PlaybackEvent::Seeking { .. }
            | PlaybackEvent::Fallback { .. }
            | PlaybackEvent::Media { .. }
            | PlaybackEvent::Decoding { .. }
            | PlaybackEvent::Output { .. }
            | PlaybackEvent::Audio { .. }
            | PlaybackEvent::Subtitles { .. }
            | PlaybackEvent::SubtitleTracks { .. }
            | PlaybackEvent::Progress { .. }
            | PlaybackEvent::Refused { .. } => None,
        }
    }

    /// The loop's look at `now`: a record every [`SAVE_EVERY`] while the file plays.
    pub(crate) fn tick(&mut self, now: Duration) -> Option<Save> {
        let due = self.next(now)?;
        if now < due {
            return None;
        }
        self.save(None, now)
    }

    /// When the next timed record is due, while a file plays.
    pub(crate) fn next(&self, _now: Duration) -> Option<Duration> {
        let t = self.track.as_ref()?;
        (t.playing && t.started && !t.watched).then_some(t.since + SAVE_EVERY)
    }

    /// The record for the position last read (or the end), if one is to be made.
    fn save(&mut self, end: Option<End>, now: Duration) -> Option<Save> {
        let t = self.track.as_mut()?;
        t.since = now;
        if !t.started || t.seeking || t.watched {
            return None;
        }
        let in_credits = t.credits.is_some_and(|c| t.position >= Some(c));
        let recording = match end {
            Some(End::Finished) => Recording::Watched,
            _ if in_credits => Recording::Watched,
            // a stop the user asked may take the resume point away; nothing else does
            Some(
                End::Stopped
                | End::Replaced
                | End::TvStandby
                | End::SourceLost
                | End::ModeGone
                | End::Failed(_),
            )
            | None => Recording::at(end, t.position?, t.duration)?,
        };
        let first = !t.saved;
        t.saved = true;
        t.watched = recording == Recording::Watched;
        Some(Save {
            path: t.path.clone(),
            item: t.item,
            recording,
            duration: t.duration,
            first,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tern_api::playback::{Failure, FailureKind};

    const S: SessionId = SessionId(3);
    const FILM: Duration = Duration::from_secs(7200);

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn started(item: Option<ItemId>) -> Recorder {
        let mut r = Recorder::default();
        assert_eq!(
            r.begin(S, PathBuf::from("/storage/videos/a.mkv"), item, secs(0)),
            None
        );
        assert_eq!(
            r.event(&PlaybackEvent::Opening { session: S }, secs(0)),
            None
        );
        assert_eq!(
            r.event(&PlaybackEvent::Started { session: S }, secs(1)),
            None
        );
        r
    }

    #[test]
    fn a_pause_a_stop_and_every_30_s_are_recorded() {
        let mut r = started(None);
        r.observe(S, secs(100), FILM);
        assert_eq!(r.next(secs(1)), Some(secs(31)));
        assert_eq!(r.tick(secs(30)), None);
        let s = r.tick(secs(31)).expect("30 s on");
        assert_eq!(s.recording, Recording::Resume(secs(100)));
        assert!(s.first && s.item.is_none());
        assert_eq!(s.duration, Some(FILM));
        r.observe(S, secs(130), FILM);
        let s = r
            .event(&PlaybackEvent::Paused { session: S }, secs(40))
            .expect("paused");
        assert_eq!(
            (s.recording, s.first),
            (Recording::Resume(secs(130)), false)
        );
        // paused: no timed record
        assert_eq!(r.next(secs(100)), None);
        assert_eq!(r.tick(secs(1000)), None);
        r.event(&PlaybackEvent::Resumed { session: S }, secs(1000));
        r.observe(S, secs(200), FILM);
        let s = r
            .event(
                &PlaybackEvent::Ended {
                    session: S,
                    end: End::Stopped,
                },
                secs(1010),
            )
            .expect("stopped");
        assert_eq!(s.recording, Recording::Resume(secs(200)));
        // over: nothing more
        assert_eq!(r.tick(secs(5000)), None);
    }

    #[test]
    fn nothing_before_the_start_nor_before_the_resume_seek_lands() {
        let mut r = Recorder::default();
        r.begin(S, PathBuf::from("/x.mkv"), Some(ItemId(4)), secs(0));
        r.seeking(S);
        // stopped while opening: nothing
        let end = PlaybackEvent::Ended {
            session: S,
            end: End::Stopped,
        };
        assert_eq!(r.event(&end, secs(1)), None);
        let mut r = Recorder::default();
        r.begin(S, PathBuf::from("/x.mkv"), Some(ItemId(4)), secs(0));
        r.seeking(S);
        r.event(&PlaybackEvent::Started { session: S }, secs(1));
        // the file's start, before the seek lands: not taken
        r.observe(S, secs(0), FILM);
        assert_eq!(
            r.event(&PlaybackEvent::Paused { session: S }, secs(2)),
            None
        );
        r.event(&PlaybackEvent::Seeked { session: S }, secs(3));
        r.observe(S, secs(2395), FILM);
        let s = r.event(&end, secs(4)).expect("stopped");
        assert_eq!(s.recording, Recording::Resume(secs(2395)));
        assert_eq!(s.item, Some(ItemId(4)));
    }

    #[test]
    fn watched_once_past_the_mark_or_at_the_end() {
        let mut r = started(None);
        r.observe(S, secs(6500), FILM);
        let s = r.tick(secs(40)).expect("timed");
        assert_eq!(s.recording, Recording::Watched);
        // watched: no more records for the session, not even at its end
        r.observe(S, secs(6600), FILM);
        assert_eq!(r.tick(secs(100)), None);
        let end = PlaybackEvent::Ended {
            session: S,
            end: End::Finished,
        };
        assert_eq!(r.event(&end, secs(200)), None);
        // played to its end without a record before: watched
        let mut r = started(None);
        r.observe(S, secs(10), Duration::ZERO);
        let s = r.event(&end, secs(5)).expect("the end");
        assert_eq!(s.recording, Recording::Watched);
        assert_eq!(s.duration, None);
    }

    /// An episode is watched from its credits on when they start before the usual mark, and
    /// from the usual mark on when they start after it; replaced or stopped there, too.
    #[test]
    fn an_episode_in_its_credits_is_watched() {
        const EPISODE: Duration = Duration::from_secs(2700);
        // the usual mark of 45 minutes: 2430 s (90 %)
        let at = |credits: Option<u64>, position: u64| {
            let mut r = started(Some(ItemId(7)));
            if let Some(c) = credits {
                r.credits(S, secs(c));
            }
            // another session's change nothing
            r.credits(SessionId(9), secs(0));
            r.observe(S, secs(position), EPISODE);
            r
        };
        let table = [
            (Some(2100), 2099, false),
            (Some(2100), 2100, true),
            (Some(2600), 2429, false),
            (Some(2600), 2430, true),
            (None, 2429, false),
            (None, 2430, true),
        ];
        for (credits, position, watched) in table {
            let expected = if watched {
                Recording::Watched
            } else {
                Recording::Resume(secs(position))
            };
            let why = format!("{credits:?} at {position}");
            // the next one played over it
            let s = at(credits, position)
                .begin(SessionId(4), PathBuf::from("/b.mkv"), None, secs(9))
                .expect("replaced");
            assert_eq!(s.recording, expected, "{why}");
            // stopped, by the user or not; paused; the timed record
            for end in [End::Stopped, End::TvStandby, End::SourceLost] {
                let ended = PlaybackEvent::Ended { session: S, end };
                let s = at(credits, position).event(&ended, secs(9)).expect("ended");
                assert_eq!(s.recording, expected, "{why}, {end:?}");
            }
            let paused = PlaybackEvent::Paused { session: S };
            let s = at(credits, position)
                .event(&paused, secs(9))
                .expect("paused");
            assert_eq!(s.recording, expected, "{why}");
            let s = at(credits, position).tick(secs(31)).expect("timed");
            assert_eq!(s.recording, expected, "{why}");
        }
        // before any position was read: nothing, as ever
        let mut r = started(None);
        r.credits(S, secs(0));
        assert_eq!(
            r.event(&PlaybackEvent::Paused { session: S }, secs(2)),
            None
        );
    }

    #[test]
    fn a_stop_in_the_first_minute_or_a_failure_records_as_the_rule_says() {
        let mut r = started(None);
        r.observe(S, secs(45), FILM);
        let s = r
            .event(
                &PlaybackEvent::Ended {
                    session: S,
                    end: End::Stopped,
                },
                secs(50),
            )
            .expect("stopped");
        assert_eq!(s.recording, Recording::NoResume);
        let mut r = started(None);
        r.observe(S, secs(900), FILM);
        let failed = End::Failed(Failure {
            kind: FailureKind::Unreadable,
            errno: Some(5),
        });
        let s = r
            .event(
                &PlaybackEvent::Ended {
                    session: S,
                    end: failed,
                },
                secs(50),
            )
            .expect("failed");
        assert_eq!(s.recording, Recording::Resume(secs(900)));
        // a failure, or an end the TV's policies made, in the first minute: the resume point
        // the file had stays (nothing recorded); a pause or a timed record there neither
        for end in [failed, End::TvStandby, End::SourceLost, End::ModeGone] {
            let mut r = started(None);
            r.observe(S, secs(20), FILM);
            assert_eq!(r.tick(secs(31)), None, "{end:?}");
            assert_eq!(
                r.event(&PlaybackEvent::Paused { session: S }, secs(32)),
                None
            );
            let ended = PlaybackEvent::Ended { session: S, end };
            assert_eq!(r.event(&ended, secs(33)), None, "{end:?}");
        }
        // another session's events are not this one's
        let mut r = started(None);
        assert_eq!(
            r.event(
                &PlaybackEvent::Paused {
                    session: SessionId(9)
                },
                secs(2)
            ),
            None
        );
    }

    /// A file replaced by another: recorded where it was as the other begins (its `Ended`
    /// comes after, for a session no longer followed); a file still opening, nothing.
    #[test]
    fn a_replaced_file_is_recorded_as_the_next_begins() {
        let mut r = started(Some(ItemId(7)));
        r.observe(S, secs(900), FILM);
        let s = r
            .begin(SessionId(4), PathBuf::from("/y.mkv"), None, secs(10))
            .expect("the replaced file's record");
        assert_eq!(
            (s.recording, s.item, s.path),
            (
                Recording::Resume(secs(900)),
                Some(ItemId(7)),
                PathBuf::from("/storage/videos/a.mkv")
            )
        );
        let ended = PlaybackEvent::Ended {
            session: S,
            end: End::Replaced,
        };
        assert_eq!(r.event(&ended, secs(11)), None);
        // the new one is followed; replaced before it started: nothing
        assert_eq!(
            r.begin(SessionId(5), PathBuf::from("/z.mkv"), None, secs(12)),
            None
        );
        // replaced in its first minute, as the user's stop: the point goes
        let mut r = started(None);
        r.observe(S, secs(30), FILM);
        let s = r
            .begin(SessionId(4), PathBuf::from("/y.mkv"), None, secs(10))
            .expect("a record");
        assert_eq!(s.recording, Recording::NoResume);
    }
}
