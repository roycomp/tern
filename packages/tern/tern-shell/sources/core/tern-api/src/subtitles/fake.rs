// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The search for subtitles online as a UI's tests see it: the core's rules (the module
//! above), with a provider that is never asked. A `Find` begins at once
//! ([`Step::Searching`]); the test says how it goes ([`FakeSubtitles::step`]) and ends: found
//! ([`FakeSubtitles::found`], whose track the fake session then has and shows) or not
//! ([`FakeSubtitles::fail`]). Whether a key and an account are there is the fake settings'
//! ([`crate::fake::FakeCore::send`] with a `Set`); a test can have the provider refuse them
//! ([`FakeSubtitles::refuse_key`], [`FakeSubtitles::refuse_account`]).

use super::{
    AccountState, Content, FindError, FindId, KeyState, LANGUAGES, Language, Match, Offer, Refusal,
    Shown, Step, SubtitlesEvent, SubtitlesRequest, Timing, languages,
};
use crate::CoreEvent;
use crate::playback::SessionId;
use crate::playback::fake::FakeSessions;
use crate::settings::{Snapshot, Value};

/// The release the fake's finds were made for: the track's title.
pub const FAKE_RELEASE: &str = "Some.Film.2020.1080p.BluRay.x264-GRP";

/// The `Find` that runs.
#[derive(Clone, Debug)]
struct Running {
    id: FindId,
    session: SessionId,
    language: Language,
    content: Content,
}

/// The search, by the core's rules: see the module's comment.
#[derive(Clone, Debug, Default)]
pub struct FakeSubtitles {
    running: Option<Running>,
    key_refused: bool,
    account_refused: bool,
}

impl FakeSubtitles {
    /// The `Find` running, if one is.
    pub fn running(&self) -> Option<FindId> {
        self.running.as_ref().map(|r| r.id)
    }

    /// The provider refuses the key from now on (true), as the offer says after a search.
    pub fn refuse_key(&mut self, refused: bool) {
        self.key_refused = refused;
    }

    /// The provider refuses the account from now on (true).
    pub fn refuse_account(&mut self, refused: bool) {
        self.account_refused = refused;
    }

    fn offer(&self, settings: &Snapshot) -> Offer {
        let value = |key: &str| settings.get(key).map(|s| &s.value);
        let secret = |key: &str| matches!(value(key), Some(Value::Secret { set: true, .. }));
        let named = matches!(value("library.opensubtitles_user"),
            Some(Value::Text(t)) if !t.is_empty());
        let mut wanted = Vec::new();
        for key in ["player.subtitle_language", "player.audio_language"] {
            if let Some(Value::Text(t)) = value(key) {
                wanted.extend(t.split(',').map(|c| c.trim().to_string()));
            }
        }
        let (languages, preferred) = languages(&wanted);
        Offer {
            key: match secret("library.opensubtitles_key") {
                false => KeyState::Missing,
                true if self.key_refused => KeyState::Refused,
                true => KeyState::Set,
            },
            account: match named && secret("library.opensubtitles_password") {
                false => AccountState::None,
                true if self.account_refused => AccountState::Refused,
                true => AccountState::Set,
            },
            languages,
            preferred,
        }
    }

    /// A UI's request, answered as the core answers it.
    pub(crate) fn request(
        &mut self,
        r: &SubtitlesRequest,
        settings: &Snapshot,
        current: Option<SessionId>,
    ) -> Vec<CoreEvent> {
        let refused = |refusal| {
            vec![CoreEvent::from(SubtitlesEvent::Refused {
                request: r.clone(),
                refusal,
            })]
        };
        match r {
            SubtitlesRequest::Offer { id } => vec![
                SubtitlesEvent::Offer {
                    id: *id,
                    offer: self.offer(settings),
                }
                .into(),
            ],
            SubtitlesRequest::Find {
                id,
                session,
                language,
                content,
            } => {
                if current != Some(*session) {
                    return refused(Refusal::NotCurrent);
                }
                let known = |(c, v): &(&str, Option<&str>)| Language::new(c, *v) == *language;
                if !LANGUAGES.iter().any(known) {
                    return refused(Refusal::NoSuchLanguage);
                }
                let mut out = self.fail(FindError::Cancelled);
                self.running = Some(Running {
                    id: *id,
                    session: *session,
                    language: language.clone(),
                    content: *content,
                });
                match self.offer(settings).key {
                    KeyState::Missing => out.extend(self.fail(FindError::NoKey)),
                    KeyState::Set | KeyState::Refused => out.extend(self.step(Step::Searching)),
                }
                out
            }
            SubtitlesRequest::Cancel { id } => {
                if self.running() == Some(*id) {
                    self.fail(FindError::Cancelled)
                } else {
                    Vec::new()
                }
            }
        }
    }

    /// The running `Find` is at `step`; nothing when none runs.
    pub fn step(&mut self, step: Step) -> Vec<CoreEvent> {
        self.running
            .iter()
            .map(|r| SubtitlesEvent::Step { id: r.id, step }.into())
            .collect()
    }

    /// The running `Find` ends with nothing, for `error`; nothing when none runs.
    pub fn fail(&mut self, error: FindError) -> Vec<CoreEvent> {
        self.running
            .take()
            .into_iter()
            .map(|r| {
                SubtitlesEvent::Found {
                    id: r.id,
                    session: r.session,
                    result: Err(error),
                }
                .into()
            })
            .collect()
    }

    /// The running `Find` ends with a subtitle on the screen: the session's events, then its
    /// own; `Failed` while the file is still opening.
    pub(crate) fn found(
        &mut self,
        matched: Match,
        timing: Timing,
        left_today: Option<u32>,
        sessions: &mut FakeSessions,
    ) -> Vec<CoreEvent> {
        let Some(r) = self.running.take() else {
            return Vec::new();
        };
        let added = sessions.add_subtitles(r.session, &r.language, r.content, FAKE_RELEASE);
        let (result, events) = match added {
            Some((track, events)) => (
                Ok(Shown {
                    track,
                    matched,
                    timing,
                    left_today,
                }),
                events,
            ),
            None => (Err(FindError::Failed), Vec::new()),
        };
        let mut out: Vec<CoreEvent> = events.into_iter().map(CoreEvent::from).collect();
        out.push(
            SubtitlesEvent::Found {
                id: r.id,
                session: r.session,
                result,
            }
            .into(),
        );
        out
    }

    /// The sessions moved on: a `Find` for one no longer current ends.
    pub(crate) fn follow(&mut self, current: Option<SessionId>) -> Vec<CoreEvent> {
        match &self.running {
            Some(r) if current != Some(r.session) => self.fail(FindError::SessionOver),
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Request;
    use crate::fake::{FakeCore, OPEN_TIME};
    use crate::playback::tracks::{SubtitleOrigin, SubtitleSelection};
    use crate::playback::{PlaybackEvent, PlaybackRequest};
    use crate::settings::{SettingKey, SettingsId, SettingsRequest};
    use std::time::Duration;

    const S: SessionId = SessionId(1);

    fn set(core: &mut FakeCore, key: &str, value: &str) {
        core.send(
            SettingsRequest::Set {
                id: SettingsId(1),
                key: SettingKey::new(key),
                value: Value::Text(value.into()),
            }
            .into(),
        );
        core.take_ready();
    }

    fn find(id: u64, session: SessionId, region: &str) -> Request {
        SubtitlesRequest::Find {
            id: FindId(id),
            session,
            language: Language::new("por", Some(region)),
            content: Content::Full,
        }
        .into()
    }

    /// A core with a key and a film playing as session 1.
    fn playing() -> FakeCore {
        let mut core = FakeCore::new();
        set(&mut core, "library.opensubtitles_key", "invented-key-123");
        core.send(
            PlaybackRequest::Open {
                session: S,
                path: "/storage/videos/Film.mkv".into(),
            }
            .into(),
        );
        core.take_ready();
        core.advance(OPEN_TIME);
        core
    }

    fn ends(events: &[CoreEvent]) -> Vec<(u64, Result<Shown, FindError>)> {
        events
            .iter()
            .filter_map(|e| match e {
                CoreEvent::Subtitles(SubtitlesEvent::Found { id, result, .. }) => {
                    Some((id.0, *result))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_offer_follows_the_settings() {
        let mut core = FakeCore::new();
        let offer = |core: &mut FakeCore| {
            core.send(SubtitlesRequest::Offer { id: FindId(9) }.into());
            match core.take_ready().as_slice() {
                [CoreEvent::Subtitles(SubtitlesEvent::Offer { id, offer })] => {
                    assert_eq!(*id, FindId(9));
                    offer.clone()
                }
                other => panic!("{other:?}"),
            }
        };
        let o = offer(&mut core);
        assert_eq!((o.key, o.account), (KeyState::Missing, AccountState::None));
        assert_eq!((o.preferred, o.languages.len()), (0, LANGUAGES.len()));
        set(&mut core, "library.opensubtitles_key", "invented-key-123");
        set(&mut core, "library.opensubtitles_user", "someone");
        set(&mut core, "player.subtitle_language", "spa");
        set(&mut core, "player.audio_language", "eng,spa");
        let o = offer(&mut core);
        assert_eq!((o.key, o.account), (KeyState::Set, AccountState::None));
        let own: Vec<String> = o.languages[..o.preferred].iter().map(|l| l.tag()).collect();
        assert_eq!(own, ["spa", "spa-419", "eng"]);
        set(&mut core, "library.opensubtitles_password", "in vented");
        assert_eq!(offer(&mut core).account, AccountState::Set);
        core.subtitles_mut().refuse_key(true);
        core.subtitles_mut().refuse_account(true);
        let o = offer(&mut core);
        assert_eq!(
            (o.key, o.account),
            (KeyState::Refused, AccountState::Refused)
        );
    }

    #[test]
    fn a_find_ends_with_its_track_shown() {
        let mut core = playing();
        core.send(find(1, S, "BR"));
        assert_eq!(
            core.take_ready(),
            [SubtitlesEvent::Step {
                id: FindId(1),
                step: Step::Searching
            }
            .into()]
        );
        assert_eq!(core.subtitles_mut().step(Step::Downloading).len(), 1);
        let events = core.subtitles_found(Match::ThisFile, Timing::InTime, Some(4));
        let [
            CoreEvent::Playback(PlaybackEvent::SubtitleTracks { tracks, .. }),
            CoreEvent::Playback(PlaybackEvent::Subtitles { subtitles, .. }),
            CoreEvent::Subtitles(SubtitlesEvent::Found {
                result: Ok(shown), ..
            }),
        ] = events.as_slice()
        else {
            panic!("{events:?}");
        };
        let track = tracks.last().unwrap();
        assert_eq!(track.id, shown.track);
        assert_eq!(track.origin, SubtitleOrigin::Online);
        assert_eq!(track.language, "por-BR");
        assert_eq!(track.language_code.as_deref(), Some("por"));
        assert_eq!(subtitles.selection, SubtitleSelection::Track(shown.track));
        assert!(core.subtitles().running().is_none());
        // chosen like any other from now on
        core.send(
            PlaybackRequest::SelectSubtitles {
                session: S,
                track: shown.track,
            }
            .into(),
        );
        assert!(matches!(
            core.take_ready().as_slice(),
            [CoreEvent::Playback(PlaybackEvent::Subtitles { .. })]
        ));
    }

    #[test]
    fn one_runs_at_a_time_and_each_ends_once() {
        let mut core = playing();
        core.send(find(1, S, "BR"));
        core.send(find(2, S, "PT"));
        let events = core.take_ready();
        assert_eq!(ends(&events), [(1, Err(FindError::Cancelled))]);
        assert_eq!(core.subtitles().running(), Some(FindId(2)));
        // a cancel for one that is over does nothing
        core.send(SubtitlesRequest::Cancel { id: FindId(1) }.into());
        assert!(core.take_ready().is_empty());
        core.send(SubtitlesRequest::Cancel { id: FindId(2) }.into());
        assert_eq!(ends(&core.take_ready()), [(2, Err(FindError::Cancelled))]);
        core.send(find(3, S, "PT"));
        core.take_ready();
        let limit = FindError::DailyLimit {
            resets_in: Some(Duration::from_secs(7200)),
        };
        assert_eq!(ends(&core.subtitles_mut().fail(limit)), [(3, Err(limit))]);
        assert!(core.subtitles_mut().fail(limit).is_empty());
    }

    #[test]
    fn a_session_s_end_ends_its_find() {
        for stop in [true, false] {
            let mut core = playing();
            core.send(find(1, S, "BR"));
            core.take_ready();
            core.send(if stop {
                PlaybackRequest::Stop { session: S }.into()
            } else {
                PlaybackRequest::Open {
                    session: SessionId(2),
                    path: "/storage/videos/Other.mkv".into(),
                }
                .into()
            });
            assert_eq!(ends(&core.take_ready()), [(1, Err(FindError::SessionOver))]);
        }
        let mut core = playing();
        core.send(find(1, S, "BR"));
        core.take_ready();
        assert_eq!(ends(&core.finished()), [(1, Err(FindError::SessionOver))]);
    }

    #[test]
    fn what_cannot_be_taken_is_refused() {
        let mut core = playing();
        for (request, refusal) in [
            (find(1, SessionId(7), "BR"), Refusal::NotCurrent),
            (find(2, S, "XX"), Refusal::NoSuchLanguage),
        ] {
            core.send(request.clone());
            let Request::Subtitles(request) = request else {
                unreachable!()
            };
            assert_eq!(
                core.take_ready(),
                [SubtitlesEvent::Refused { request, refusal }.into()]
            );
        }
        set(&mut core, "library.opensubtitles_key", "");
        core.send(find(3, S, "BR"));
        assert_eq!(ends(&core.take_ready()), [(3, Err(FindError::NoKey))]);
    }
}
