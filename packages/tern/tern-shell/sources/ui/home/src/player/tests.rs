// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The player against the API's fake core: its requests carried to the fake, the fake's
//! answers given back, on one clock.

use std::path::PathBuf;

use tern_api::playback::{End, Failure, FailureKind, Fallback, Refusal};
use tern_api::{CoreEvent, Request};

use super::*;
use tern_api::fake::FakeCore;

mod online;
mod upnext;

const START: Duration = Duration::from_secs(1000);
/// The fake's film with chapters (13, ten minutes apart) and one audio track.
const FILM: &str = "Film 2160p.mkv";
/// The fake's file with three audio and three subtitle tracks, and no chapters.
const TRACKS: &str = "Clip 1080p.mkv";

struct Rig {
    core: FakeCore,
    p: Player,
    now: Duration,
    toasts: Vec<String>,
    ended: bool,
    /// Every request the player made, oldest first; those of the search online apart.
    asked: Vec<PlaybackRequest>,
    online: Vec<SubtitlesRequest>,
}

impl Rig {
    /// `name` opened and started, at 0:00; the opening's overlay gone.
    fn playing(name: &str) -> Rig {
        let mut core = FakeCore::new();
        core.set_clock(Monotonic::from_duration(START));
        let session = SessionId(1);
        let path = PathBuf::from("/storage/videos").join(name);
        let p = Player::open(session, name.to_string(), START);
        let mut r = Rig {
            core,
            p,
            now: START,
            toasts: Vec::new(),
            ended: false,
            asked: Vec::new(),
            online: Vec::new(),
        };
        r.send(vec![PlaybackRequest::Open { session, path }]);
        assert!(r.p.overlay_visible(r.now), "the overlay says it opens");
        let e = r.core.started();
        r.deliver(e);
        assert_eq!(r.p.phase, PlayState::Playing);
        r.wait(OVERLAY_FOR + Duration::from_millis(1));
        assert!(!r.p.shows(r.now));
        r
    }

    fn send(&mut self, requests: Vec<PlaybackRequest>) {
        for q in requests {
            self.asked.push(q.clone());
            self.core.send(Request::Playback(q));
        }
        let ready = self.core.take_ready();
        self.deliver(ready);
    }

    fn take(&mut self, out: Out) {
        if let Some(t) = out.toast {
            self.toasts.push(t);
        }
        self.ended |= out.ended;
        self.send(out.requests);
        for q in out.subtitles {
            self.online.push(q.clone());
            self.core.send(Request::Subtitles(q));
        }
        let ready = self.core.take_ready();
        self.deliver(ready);
    }

    fn deliver(&mut self, events: Vec<CoreEvent>) {
        for e in events {
            if self.ended {
                return;
            }
            let out = match e {
                CoreEvent::Playback(e) if e.session() == self.p.session => {
                    self.p.on_event(e, self.now)
                }
                CoreEvent::Subtitles(e) => self.p.on_subtitles(e, self.now),
                CoreEvent::Playback(_)
                | CoreEvent::Input(_)
                | CoreEvent::Tv(_)
                | CoreEvent::Browse(_)
                | CoreEvent::Settings(_)
                | CoreEvent::Power(_)
                | CoreEvent::Library(_)
                | CoreEvent::Sources(_)
                | CoreEvent::Setup(_)
                | CoreEvent::Backup(_) => continue,
            };
            self.take(out);
        }
    }

    fn key(&mut self, k: Key) {
        let out = self.p.key(k, false, self.now);
        self.take(out);
    }

    fn held(&mut self, k: Key) {
        let out = self.p.key(k, true, self.now);
        self.take(out);
    }

    /// A setting of the fake core's.
    fn set(&mut self, key: &str, value: &str) {
        self.core.send(Request::Settings(
            tern_api::settings::SettingsRequest::Set {
                id: tern_api::settings::SettingsId(1),
                key: tern_api::settings::SettingKey::new(key),
                value: tern_api::settings::Value::Text(value.into()),
            },
        ));
        self.core.take_ready();
    }

    /// The clocks move on together; what timed out goes, the progress asked when due.
    fn wait(&mut self, dt: Duration) {
        self.now += dt;
        let e = self.core.advance(dt);
        self.deliver(e);
        let (_, asks) = self.p.tick(self.now);
        self.send(asks);
    }

    fn last(&self) -> Option<&PlaybackRequest> {
        self.asked.last()
    }

    fn seeks(&self) -> Vec<i64> {
        self.asked
            .iter()
            .filter_map(|q| match q {
                PlaybackRequest::SeekBy { millis, .. } => Some(*millis),
                PlaybackRequest::Open { .. }
                | PlaybackRequest::Play { .. }
                | PlaybackRequest::Pause { .. }
                | PlaybackRequest::Chapter { .. }
                | PlaybackRequest::Stop { .. }
                | PlaybackRequest::CycleSubtitles { .. }
                | PlaybackRequest::CycleAudio { .. }
                | PlaybackRequest::SelectAudio { .. }
                | PlaybackRequest::SelectSubtitles { .. }
                | PlaybackRequest::SetSubtitles { .. }
                | PlaybackRequest::Progress { .. } => None,
            })
            .collect()
    }

    fn position(&self) -> Option<Duration> {
        self.p.position(self.now)
    }
}

const S1: SessionId = SessionId(1);

#[test]
fn ok_pauses_at_once_with_the_overlay_which_stays_and_ok_resumes() {
    let mut r = Rig::playing(FILM);
    r.key(Key::Select);
    assert_eq!(r.last(), Some(&PlaybackRequest::Pause { session: S1 }));
    assert_eq!(r.p.phase, PlayState::Paused, "the fake paused at once");
    assert!(r.p.overlay_visible(r.now));
    assert_eq!(r.p.control, Control::PlayPause);
    // paused, it stays
    r.wait(Duration::from_secs(60));
    assert!(r.p.overlay_visible(r.now));
    // OK on Play/Pause resumes; the overlay goes its while after
    r.key(Key::Select);
    assert_eq!(r.last(), Some(&PlaybackRequest::Play { session: S1 }));
    assert_eq!(r.p.phase, PlayState::Playing);
    r.wait(OVERLAY_FOR - Duration::from_millis(100));
    assert!(r.p.overlay_visible(r.now));
    r.wait(Duration::from_millis(200));
    assert!(!r.p.shows(r.now));
    // Play/Pause does the same as OK
    r.key(Key::PlayPause);
    assert_eq!(r.last(), Some(&PlaybackRequest::Pause { session: S1 }));
    assert!(r.p.overlay_visible(r.now));
}

#[test]
fn a_pause_of_the_cores_brings_the_overlay_up() {
    let mut r = Rig::playing(FILM);
    let out = r.p.on_event(PlaybackEvent::Paused { session: S1 }, r.now);
    assert_eq!(out, Out::default());
    assert!(r.p.overlay_visible(r.now + Duration::from_secs(600)));
}

#[test]
fn left_and_right_skip_ten_seconds_with_only_the_thin_bar_and_keep_skipping() {
    let mut r = Rig::playing(FILM);
    r.wait(Duration::from_secs(30));
    let from = r.position().expect("a position");
    r.key(Key::Right);
    assert_eq!(r.seeks(), vec![10_000]);
    assert!(r.p.bar_visible(r.now));
    assert!(!r.p.overlay_visible(r.now), "never the overlay");
    // the bar shows where the skips go, at once; a second press goes on from there
    r.key(Key::Right);
    assert_eq!(r.seeks(), vec![10_000, 10_000]);
    assert_eq!(r.position(), Some(from + Duration::from_secs(20)));
    r.key(Key::Left);
    assert_eq!(r.position(), Some(from + Duration::from_secs(10)));
    assert!(!r.p.overlay_visible(r.now));
    // a held key seeks at most every 300 ms
    r.held(Key::Right);
    assert_eq!(r.seeks().len(), 3);
    r.wait(SEEK_REPEAT);
    r.held(Key::Right);
    assert_eq!(r.seeks().len(), 4);
    // fast forward and rewind: 10 s; skip forward and back: 60 s
    for k in [
        Key::FastForward,
        Key::Rewind,
        Key::SkipForward,
        Key::SkipBackward,
    ] {
        r.key(k);
    }
    assert_eq!(r.seeks()[4..], [10_000, -10_000, 60_000, -60_000]);
    // the bar goes 3 s after the last, and the core's position is shown again
    r.wait(BAR_FOR + Duration::from_millis(1));
    assert!(!r.p.shows(r.now));
    let core = r.core.progress().map(|p| p.position);
    r.wait(SKIP_TRUST);
    assert!(r.position() >= core);
}

#[test]
fn up_and_down_step_chapters_or_as_far_as_set_without_them() {
    let mut r = Rig::playing(FILM);
    r.wait(Duration::from_secs(70));
    r.key(Key::Up);
    assert_eq!(
        r.last(),
        Some(&PlaybackRequest::Chapter {
            session: S1,
            step: ChapterStep::Next
        })
    );
    assert!(r.p.bar_visible(r.now) && r.p.bar_chapter);
    assert!(!r.p.overlay_visible(r.now));
    assert_eq!(
        r.position(),
        Some(Duration::from_secs(600)),
        "chapter 2's start"
    );
    assert_eq!(r.p.chapter(r.now), Some(1));
    // within a chapter's first 5 s, Down goes to the one before
    r.key(Key::Down);
    assert_eq!(r.position(), Some(Duration::ZERO));
    // the fake agrees once the seeks have landed (and has played on a little since)
    r.wait(SETTLE + Duration::from_millis(10));
    assert!(
        r.core
            .progress()
            .is_some_and(|p| p.position < Duration::from_secs(1))
    );

    let mut r = Rig::playing(TRACKS);
    r.wait(Duration::from_secs(70));
    let from = r.position().expect("a position");
    r.key(Key::Up);
    assert!(matches!(r.last(), Some(PlaybackRequest::Chapter { .. })));
    assert_eq!(r.position(), Some(from + Duration::from_secs(300)));
    // the fake agrees once it has landed
    r.wait(SETTLE + Duration::from_millis(10));
    let there = r.core.progress().map(|p| p.position).expect("playing");
    assert!(there.abs_diff(from + Duration::from_secs(300)) < Duration::from_secs(1));
    // as far as the file's opening found it set, within the file
    let m = r.p.facts.media.as_deref_mut().expect("the file read");
    m.step_without_chapters = Duration::from_secs(120);
    let from = r.position().expect("a position");
    r.key(Key::Down);
    assert_eq!(r.position(), Some(from - Duration::from_secs(120)));
    r.key(Key::Down);
    r.key(Key::Down);
    r.key(Key::Down);
    assert_eq!(r.position(), Some(Duration::ZERO));
    let m = r.p.facts.media.as_deref_mut().expect("the file read");
    m.duration = Some(Duration::from_secs(90));
    r.key(Key::Up);
    assert_eq!(
        r.position(),
        Some(Duration::ZERO),
        "less than a step is left: Up stays"
    );
    // before the core has read the file: five minutes
    r.p.facts.media = None;
    let from = r.position().expect("a position");
    r.key(Key::Up);
    assert_eq!(r.position(), Some(from + Duration::from_secs(300)));
}

#[test]
fn back_closes_a_list_then_the_overlay_then_stops() {
    let mut r = Rig::playing(TRACKS);
    r.key(Key::Select);
    r.key(Key::Right);
    r.key(Key::Select);
    assert!(r.p.popup.is_some());
    r.key(Key::Back);
    assert!(r.p.popup.is_none() && r.p.overlay_visible(r.now));
    r.key(Key::Back);
    assert!(!r.p.shows(r.now));
    assert!(!r.ended);
    r.key(Key::Back);
    assert_eq!(r.last(), Some(&PlaybackRequest::Stop { session: S1 }));
    assert!(r.ended);
    assert!(r.toasts.is_empty(), "a stop asked for says nothing");
    // with the thin bar up, Back stops too
    let mut r = Rig::playing(FILM);
    r.key(Key::Right);
    r.key(Key::Back);
    assert!(r.ended);
    // and Stop stops whatever shows
    let mut r = Rig::playing(FILM);
    r.key(Key::Select);
    r.key(Key::Stop);
    assert!(r.ended);
}

#[test]
fn the_controls_are_audio_play_pause_subtitles_and_info_and_left_and_right_move_along_them() {
    let r = Rig::playing(TRACKS);
    assert_eq!(
        r.p.controls(),
        vec![
            Control::Audio,
            Control::PlayPause,
            Control::Subtitles,
            Control::Info
        ]
    );
    let mut r = Rig::playing(FILM);
    // one audio track and no subtitles: Audio shows what plays, Subtitles gets some online;
    // no chapters button and no stop button, though the file has chapters
    assert_eq!(r.p.controls(), Control::ALL);
    r.key(Key::Select);
    assert_eq!(
        r.p.control,
        Control::PlayPause,
        "the focus starts in the middle"
    );
    let seeks = r.seeks().len();
    r.key(Key::Right);
    assert_eq!(r.p.control, Control::Subtitles);
    r.key(Key::Right);
    assert_eq!(r.p.control, Control::Info);
    r.held(Key::Right);
    assert_eq!(r.p.control, Control::Info, "the row's end");
    for _ in 0..4 {
        r.key(Key::Left);
    }
    assert_eq!(r.p.control, Control::Audio, "the row's start");
    assert_eq!(r.seeks().len(), seeks, "no skip while the overlay shows");
    // Up and Down still step chapters over the overlay, as without it
    r.key(Key::Up);
    assert!(matches!(r.last(), Some(PlaybackRequest::Chapter { .. })));
    assert!(r.p.overlay_visible(r.now));
}

#[test]
fn info_toggles_the_files_facts_and_back_closes_them_before_the_overlay() {
    let mut r = Rig::playing(TRACKS);
    r.key(Key::Info);
    assert!(
        r.p.overlay_visible(r.now) && !r.p.info_visible(r.now),
        "none by default"
    );
    r.key(Key::Right);
    r.key(Key::Right);
    assert_eq!(r.p.control, Control::Info);
    let asked = r.asked.len();
    r.key(Key::Select);
    assert!(r.p.info_visible(r.now));
    assert_eq!(r.asked.len(), asked, "nothing asked of the core");
    // the facts keep the overlay up while playing, as a list does
    r.wait(OVERLAY_FOR * 3);
    assert!(r.p.info_visible(r.now));
    // OK again hides them, and the overlay times out again
    r.key(Key::Select);
    assert!(!r.p.info_visible(r.now) && r.p.overlay_visible(r.now));
    r.wait(OVERLAY_FOR + Duration::from_millis(1));
    assert!(!r.p.shows(r.now));
    // Back: the facts, then the overlay, then the file
    r.key(Key::Info);
    r.key(Key::Right);
    r.key(Key::Right);
    r.key(Key::Select);
    assert!(r.p.info_visible(r.now));
    r.key(Key::Back);
    assert!(!r.p.info_visible(r.now) && r.p.overlay_visible(r.now));
    r.key(Key::Back);
    assert!(!r.p.shows(r.now) && !r.ended);
    // brought up again: without the facts
    r.key(Key::Info);
    assert!(r.p.overlay_visible(r.now) && !r.p.info_visible(r.now));
    r.key(Key::Back);
    r.key(Key::Back);
    assert!(r.ended);
}

#[test]
fn the_heading_is_the_titles_and_follows_the_library() {
    use tern_api::library::{Artwork, Details, Item as LibItem, ItemId, MatchState, Title};
    let episode = |details: bool| LibItem {
        id: ItemId(7),
        title: Title::Episode {
            show: "Harbour Lights".into(),
            season: Some(1),
            episodes: vec![2],
            hint: None,
            aired: None,
        },
        year: None,
        state: Default::default(),
        artwork: Some(Box::new(Artwork {
            logo: Some(tern_api::library::PictureId(33)),
            ..Artwork::default()
        })),
        show: None,
        matched: MatchState::Matched,
        details: details.then(|| {
            Box::new(Details {
                title: "The Long Pier".into(),
                ..Details::default()
            })
        }),
        show_details: None,
    };
    let h = Heading::of(&episode(true));
    assert_eq!(h.line.as_deref(), Some("S01E02 \u{b7} The Long Pier"));
    assert_eq!(h.name, "Harbour Lights", "the show's name, for no logo");
    assert_eq!(
        h.logo,
        Some(tern_api::library::PictureId(33)),
        "the show's logo"
    );
    assert!(!Heading::wants_more(&episode(true)));
    assert!(
        Heading::wants_more(&episode(false)),
        "an episode without its name"
    );
    let mut unmatched = episode(false);
    unmatched.matched = MatchState::Unmatched;
    assert!(!Heading::wants_more(&unmatched), "nothing more to know");
    // a film: its logo and name, no line
    let mut film = episode(true);
    film.title = Title::Film {
        title: "Ten Lanterns".into(),
        edition: None,
        part: None,
    };
    assert_eq!(Heading::of(&film).line, None);
    // the player follows the library's answer for its item, and only for it
    let mut p = Player::open(S1, "Harbour Lights S01E02".into(), START);
    p.heading = Heading::of(&episode(false));
    assert_eq!(p.heading.line.as_deref(), Some("S01E02"));
    let mut other = episode(true);
    other.id = ItemId(8);
    assert!(!p.item_changed(&other));
    assert!(p.item_changed(&episode(true)));
    assert_eq!(
        p.heading.line.as_deref(),
        Some("S01E02 \u{b7} The Long Pier")
    );
    // a file from a folder: its name, nothing else
    let p = Player::open(S1, "Clip".into(), START);
    assert_eq!(p.heading, Heading::file("Clip"));
}

#[test]
fn the_audio_list_opens_on_what_plays_and_a_choice_applies_through_the_core() {
    let mut r = Rig::playing(TRACKS);
    r.key(Key::Select);
    r.key(Key::Left);
    r.key(Key::Select);
    assert_eq!(
        r.p.popup,
        Some(Popup {
            kind: ListKind::Audio,
            focus: 0
        })
    );
    let items = r.p.items(ListKind::Audio);
    assert_eq!(items.len(), 3);
    assert!(items[0].current && items[0].enabled);
    assert!(!items[2].enabled, "a track that can't play here");
    r.key(Key::Down);
    r.key(Key::Select);
    assert_eq!(
        r.last(),
        Some(&PlaybackRequest::SelectAudio {
            session: S1,
            track: TrackId(2)
        })
    );
    // the list closed, the overlay stays; it follows the core's answer
    assert!(r.p.popup.is_none() && r.p.overlay_visible(r.now));
    assert_eq!(r.p.facts.audio.and_then(|a| a.track), Some(TrackId(2)));
    assert!(r.p.items(ListKind::Audio)[1].current);
    // a track that can't play: why, and nothing asked
    r.key(Key::Select);
    assert_eq!(r.p.popup.map(|p| p.focus), Some(1), "on what plays");
    r.key(Key::Down);
    r.key(Key::Down);
    let asked = r.asked.len();
    r.key(Key::Select);
    assert_eq!(r.asked.len(), asked);
    assert!(
        r.toasts
            .last()
            .is_some_and(|t| t.starts_with("Can't play here"))
    );
    assert!(r.p.popup.is_some(), "the list stays for another choice");
    // a list keeps the overlay up while playing
    r.key(Key::PlayPause);
    assert_eq!(r.p.phase, PlayState::Playing);
    r.wait(OVERLAY_FOR * 3);
    assert!(r.p.overlay_visible(r.now));
}

#[test]
fn the_subtitles_list_has_off_first_and_each_choice_asks_the_core() {
    let mut r = Rig::playing(TRACKS);
    r.key(Key::Select);
    r.key(Key::Right);
    assert_eq!(r.p.control, Control::Subtitles);
    r.key(Key::Select);
    let items = r.p.items(ListKind::Subtitles);
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(labels[..3], ["Off", "Forced only", "Get more subs\u{2026}"]);
    assert_eq!(items.len(), 6);
    // on what shows: a file starts on Off
    assert_eq!(r.p.popup.map(|p| p.focus), Some(0));
    r.key(Key::Down);
    r.key(Key::Select);
    assert_eq!(
        r.last(),
        Some(&PlaybackRequest::SetSubtitles {
            session: S1,
            mode: SubtitleMode::ForcedOnly
        })
    );
    r.key(Key::Select);
    assert_eq!(r.p.popup.map(|p| p.focus), Some(1));
    r.key(Key::Up);
    r.key(Key::Select);
    assert_eq!(
        r.last(),
        Some(&PlaybackRequest::SetSubtitles {
            session: S1,
            mode: SubtitleMode::Off
        })
    );
    assert_eq!(
        r.p.facts.subtitles.map(|s| s.selection),
        Some(SubtitleSelection::Off)
    );
    r.key(Key::Select);
    r.key(Key::Down);
    r.key(Key::Down);
    r.key(Key::Down);
    r.key(Key::Select);
    assert_eq!(
        r.p.facts.subtitles.map(|s| s.selection),
        Some(SubtitleSelection::Track(TrackId(4)))
    );
    // one Tern can't show: why, and nothing asked
    r.key(Key::Select);
    r.held(Key::Down);
    r.held(Key::Down);
    assert_eq!(r.p.popup.map(|p| p.focus), Some(5));
    let asked = r.asked.len();
    r.key(Key::Select);
    assert_eq!(r.asked.len(), asked);
    assert!(r.toasts.last().is_some_and(|t| t.contains("can't show")));
}

#[test]
fn the_remotes_info_audio_and_subtitle_keys_act_as_in_the_text_ui() {
    let mut r = Rig::playing(TRACKS);
    r.key(Key::Info);
    assert!(r.p.overlay_visible(r.now));
    assert_eq!(r.p.phase, PlayState::Playing, "without pausing");
    r.key(Key::Info);
    assert!(!r.p.shows(r.now));
    r.key(Key::Green);
    assert_eq!(r.last(), Some(&PlaybackRequest::CycleAudio { session: S1 }));
    assert_eq!(r.p.control, Control::Audio);
    assert_eq!(r.p.facts.audio.and_then(|a| a.track), Some(TrackId(2)));
    r.key(Key::Subtitle);
    assert_eq!(
        r.last(),
        Some(&PlaybackRequest::CycleSubtitles { session: S1 })
    );
    assert_eq!(r.p.control, Control::Subtitles);
    // the keys that act once don't on a held key's repeats
    let asked = r.asked.len();
    r.held(Key::Audio);
    r.held(Key::Select);
    assert_eq!(r.asked.len(), asked);
}

#[test]
fn the_tvs_stops_and_failures_end_with_a_message() {
    let mut r = Rig::playing(FILM);
    r.key(Key::Select);
    let e = r.core.tv_standby();
    r.deliver(e);
    assert!(r.ended);
    assert_eq!(
        r.toasts.last().map(String::as_str),
        Some("Stopped Film 2160p.mkv: the TV went to standby")
    );
    let mut r = Rig::playing(FILM);
    let e = r.core.mode_gone();
    r.deliver(e);
    assert!(r.ended && r.toasts.last().is_some_and(|t| t.contains("picture mode")));
    let mut r = Rig::playing(FILM);
    let out = r.p.on_event(
        PlaybackEvent::Ended {
            session: S1,
            end: End::SourceLost,
        },
        r.now,
    );
    assert!(out.ended && out.toast.is_some_and(|t| t.contains("another input")));
    let mut r = Rig::playing(FILM);
    let e = r.core.failed(Failure {
        kind: FailureKind::Decoder,
        errno: None,
    });
    r.deliver(e);
    assert!(
        r.ended
            && r.toasts
                .last()
                .is_some_and(|t| t.starts_with("Couldn't play"))
    );
    // the file's end says nothing
    let mut r = Rig::playing(FILM);
    let e = r.core.finished();
    r.deliver(e);
    assert!(r.ended && r.toasts.is_empty());
}

#[test]
fn a_refused_open_or_choice_and_a_fallback_are_said() {
    let mut p = Player::open(S1, "A".into(), START);
    let out = p.on_event(
        PlaybackEvent::Refused {
            request: PlaybackRequest::Open {
                session: S1,
                path: PathBuf::from("/a.mkv"),
            },
            refusal: Refusal::NoPlayer,
        },
        START,
    );
    assert!(out.ended);
    assert_eq!(
        out.toast.as_deref(),
        Some("Couldn't play A: the player isn't available")
    );
    let mut r = Rig::playing(TRACKS);
    let out = r.p.on_event(
        PlaybackEvent::Refused {
            request: PlaybackRequest::SelectAudio {
                session: S1,
                track: TrackId(3),
            },
            refusal: Refusal::NotPlayable,
        },
        r.now,
    );
    assert_eq!(out.toast.as_deref(), Some("That track can't play here"));
    let e = r.core.fallback(Fallback::Silent, None);
    r.deliver(e);
    assert!(r.toasts.last().is_some_and(|t| t.contains("without sound")));
    assert!(!r.ended);
    // a refused seek is taken back from what the bar shows
    let from = r.position().expect("a position");
    r.key(Key::Right);
    let out = r.p.on_event(
        PlaybackEvent::Refused {
            request: PlaybackRequest::SeekBy {
                session: S1,
                millis: 10_000,
            },
            refusal: Refusal::Busy,
        },
        r.now,
    );
    assert_eq!(out, Out::default());
    assert!(r.position() <= Some(from + Duration::from_secs(10)));
}

#[test]
fn progress_is_asked_each_second_only_while_something_shows_it_playing() {
    let mut r = Rig::playing(FILM);
    let progress = |r: &Rig| {
        r.asked
            .iter()
            .filter(|q| matches!(q, PlaybackRequest::Progress { .. }))
            .count()
    };
    // nothing shows: nothing asked
    let n = progress(&r);
    r.wait(Duration::from_secs(5));
    assert_eq!(progress(&r), n);
    assert_eq!(r.p.next_deadline(r.now), None);
    // the overlay up while playing: each second, and its end is a deadline
    r.key(Key::Info);
    r.wait(Duration::from_millis(1));
    let n = progress(&r);
    for _ in 0..3 {
        r.wait(SAMPLE_EVERY);
    }
    assert_eq!(progress(&r), n + 3);
    assert!(
        r.p.next_deadline(r.now)
            .is_some_and(|t| t <= r.now + SAMPLE_EVERY)
    );
    // paused: asked once more as it settles, then not
    r.key(Key::Select);
    r.wait(SETTLE + Duration::from_millis(1));
    let n = progress(&r);
    r.wait(Duration::from_secs(5));
    assert_eq!(progress(&r), n);
}

#[test]
fn every_key_is_safe_in_every_state() {
    use tern_api::subtitles::Timing;
    let mut r = Rig::playing(TRACKS);
    for (i, a) in Key::ALL.iter().enumerate() {
        for b in Key::ALL.iter().skip(i % 7).step_by(5) {
            if r.ended {
                r = Rig::playing(if i % 2 == 0 { FILM } else { TRACKS });
                if i % 4 < 2 {
                    r.set("library.opensubtitles_key", "invented-key-123");
                }
            }
            r.key(*a);
            r.held(*b);
            r.wait(Duration::from_millis(150));
            assert!(r.p.controls().contains(&r.p.control));
            if let Some(p) = r.p.popup {
                assert!(p.focus < r.p.items(p.kind).len().max(1));
            }
            // a search asked by the keys ends one way or another
            let events = match i % 3 {
                0 => r
                    .core
                    .subtitles_found(Match::Likely, Timing::NotCompared, None),
                1 => r.core.subtitles_mut().fail(FindError::NothingFound),
                _ => Vec::new(),
            };
            r.deliver(events);
        }
    }
}
