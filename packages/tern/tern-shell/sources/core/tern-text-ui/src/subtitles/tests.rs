// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use super::*;
use std::time::Duration;
use tern_api::browse::EntryKind;
use tern_api::fake::{FakeCore, OPEN_TIME};
use tern_api::input::{InputEvent, KeyState as Press};
use tern_api::playback::SessionId;
use tern_api::settings::{SettingsId, SettingsRequest, Value};
use tern_api::subtitles::LANGUAGES;

use crate::app::{App, Screen};
use crate::view::{FilesView, View};

/// The model and the fake core, a film playing with its overlay gone.
struct Rig {
    app: App,
    core: FakeCore,
    now: Duration,
}

impl Rig {
    fn new(key: bool) -> Rig {
        let mut core = FakeCore::new();
        if key {
            core.send(
                SettingsRequest::Set {
                    id: SettingsId(9_000),
                    key: "library.opensubtitles_key".into(),
                    value: Value::Text("inventedKEY".into()),
                }
                .into(),
            );
            core.take_ready();
        }
        let mut r = Rig {
            app: App::new(FakeCore::roots(), core.settings()),
            core,
            now: Duration::from_secs(100),
        };
        r.key(Key::Select);
        let listed = r.core.answer(&[("Some Film.mkv", EntryKind::Video)]);
        r.tell(listed);
        r.key(Key::Select);
        for t in [OPEN_TIME, Duration::from_secs(30)] {
            r.now += t;
            let said = r.core.advance(t);
            r.tell(said);
        }
        assert_eq!(View::build(&r.app, r.now), View::Playback(None));
        r
    }

    fn tell(&mut self, events: Vec<tern_api::CoreEvent>) {
        for e in events {
            assert!(self.app.handle_event(e, self.now).is_empty());
        }
        for r in self.app.update(self.now) {
            self.core.send(r);
        }
        for e in self.core.take_ready() {
            assert!(self.app.handle_event(e, self.now).is_empty());
        }
    }

    fn key(&mut self, key: Key) -> Vec<Request> {
        let requests = self
            .app
            .handle_event(InputEvent::key(key, Press::Pressed).into(), self.now);
        for r in &requests {
            self.core.send(r.clone());
        }
        let ready = self.core.take_ready();
        self.tell(ready);
        requests
    }

    fn list(&self) -> FilesView {
        match View::build(&self.app, self.now) {
            View::Subtitles(v) => v,
            other @ (View::Files(_) | View::Settings(_) | View::Playback(_) | View::Bar(_)) => {
                panic!("not the subtitles' list: {other:?}")
            }
        }
    }

    fn focused(&self) -> (String, String) {
        let list = self.list();
        let mut on = list.rows.into_iter().filter(|r| r.focused);
        let row = on.next().expect("a focused row");
        assert!(on.next().is_none(), "one focus");
        (row.label, row.detail)
    }

    /// To "Get more subs…", from any row of the list open.
    fn go_to_more(&mut self) {
        self.key(Key::PageUp);
        while self.focused().0 != MORE {
            self.key(Key::Down);
        }
    }

    fn open(&self) -> bool {
        matches!(View::build(&self.app, self.now), View::Subtitles(_))
    }
}

#[test]
fn the_list_shows_and_chooses_the_file_s_own() {
    let mut r = Rig::new(true);
    r.key(Key::Blue);
    let list = r.list();
    let labels: Vec<&str> = list.rows.iter().map(|x| x.label.as_str()).collect();
    assert_eq!(labels[..3], ["Off", "Forced only", MORE]);
    assert!(labels.len() > 3, "the film has tracks: {labels:?}");
    let shown = list.rows.iter().filter(|x| x.detail == "Shown").count();
    assert_eq!(shown, 1);
    // each row is reached and chosen
    r.key(Key::PageUp);
    assert_eq!(r.focused().0, "Off");
    r.key(Key::Select);
    assert_eq!(r.focused(), ("Off".into(), "Shown".into()));
    r.key(Key::Down);
    r.key(Key::Select);
    assert_eq!(r.focused(), ("Forced only".into(), "Shown".into()));
    r.key(Key::Down);
    assert_eq!(r.focused().0, MORE);
    r.key(Key::Down);
    r.key(Key::Select);
    let (track, detail) = r.focused();
    assert!(track.starts_with('#'), "{track}");
    assert_eq!(detail, "Shown");
    // opened again, on what shows; Back to the video, which played on
    r.key(Key::Back);
    assert!(!r.open());
    assert_eq!(r.app.screen(), Screen::Playback);
    r.key(Key::Blue);
    assert_eq!(r.focused().0, track);
    r.key(Key::Blue);
    assert!(!r.open());
}

/// From its row: a language, its search's steps, what it got, and the next best.
#[test]
fn more_is_got_in_a_language_picked() {
    let mut r = Rig::new(true);
    r.key(Key::Blue);
    r.go_to_more();
    assert_eq!(r.focused().1, "From OpenSubtitles");
    assert!(r.key(Key::Select).is_empty(), "nothing is asked yet");
    assert_eq!(r.list().title, "Subtitles › Get more subs…");
    assert_eq!(r.list().scroll, Some((0, 1 + LANGUAGES.len())));
    let asked = r.key(Key::Select);
    let Some(Request::Subtitles(SubtitlesRequest::Find {
        language, content, ..
    })) = asked.first()
    else {
        panic!("a search: {asked:?}")
    };
    assert_eq!(*content, Content::Full);
    let name = language_name(language);
    assert_eq!(
        r.focused(),
        (MORE.into(), format!("{name}: looking for one… (OK stops)"))
    );
    let said = r.core.subtitles_mut().step(Step::Checking);
    r.tell(said);
    assert_eq!(
        r.focused().1,
        format!("{name}: checking that it fits… (OK stops)")
    );
    let before = r.list().rows.len();
    let timing = Timing::Corrected {
        shift_millis: -1_240,
        rate: true,
    };
    let said = r.core.subtitles_found(Match::SameRelease, timing, Some(17));
    r.tell(said);
    let list = r.list();
    assert_eq!(list.rows.len(), before + 1, "its track is listed");
    assert_eq!(list.rows[before].detail, "Shown");
    assert_eq!(r.focused().0, MORE, "the focus stays: again for the next");
    assert_eq!(
        list.message,
        Some(format!(
            "{name}: made for the same release, moved -1.2 s and its speed corrected · 17 more today"
        ))
    );
}

#[test]
fn only_the_forced_ones() {
    let mut r = Rig::new(true);
    r.key(Key::Blue);
    r.go_to_more();
    r.key(Key::Select);
    r.key(Key::Up);
    assert_eq!(r.focused(), ("Only the forced ones".into(), "No".into()));
    r.key(Key::Select);
    assert!(r.focused().1.starts_with("Yes"));
    // the last language, by pages; then back up
    for _ in 0..8 {
        r.key(Key::PageDown);
    }
    assert_eq!(r.focused().0, "Vietnamese");
    let asked = r.key(Key::Select);
    assert!(matches!(
        asked.as_slice(),
        [Request::Subtitles(SubtitlesRequest::Find {
            content: Content::ForcedOnly,
            language,
            ..
        })] if language.tag() == "vie"
    ));
}

/// A search stopped: by OK, by Back (the list stays), by leaving the list, by the film's end.
#[test]
fn a_search_is_stopped() {
    let begin = |r: &mut Rig| {
        r.go_to_more();
        r.key(Key::Select);
        r.key(Key::Select);
        assert!(r.core.subtitles().running().is_some());
    };
    let mut r = Rig::new(true);
    r.key(Key::Blue);
    for key in [Key::Select, Key::Back] {
        begin(&mut r);
        r.key(key);
        assert_eq!(r.core.subtitles().running(), None, "{key:?}");
        assert!(r.list().message.is_some_and(|m| m.ends_with(": stopped")));
    }
    begin(&mut r);
    r.key(Key::Blue);
    assert!(!r.open());
    assert_eq!(r.core.subtitles().running(), None);
    r.key(Key::Blue);
    assert_eq!(r.list().message, None, "a new list");
    begin(&mut r);
    // the play keys go on working
    assert!(matches!(
        r.key(Key::PlayPause).as_slice(),
        [Request::Playback(PlaybackRequest::Pause { .. })]
    ));
    assert!(r.open());
    r.key(Key::Stop);
    assert!(!r.open());
    assert_eq!(r.app.screen(), Screen::Files);
    assert_eq!(r.core.subtitles().running(), None);
}

#[test]
fn without_a_key_it_says_so() {
    let mut r = Rig::new(false);
    r.key(Key::Blue);
    r.go_to_more();
    assert_eq!(r.focused().1, "Not set up: no OpenSubtitles key");
    assert!(r.key(Key::Select).is_empty());
    assert_eq!(
        r.list().message.as_deref(),
        Some("No OpenSubtitles key is set (Settings › Media › Library)")
    );
}

/// Every way a search ends has its words, each its own.
#[test]
fn each_end_has_its_words() {
    let day = |s| FindError::DailyLimit {
        resets_in: Some(Duration::from_secs(s)),
    };
    let all = [
        FindError::NoKey,
        FindError::KeyRefused,
        FindError::AccountNeeded,
        FindError::NoNetwork,
        FindError::NothingFound,
        FindError::AllTried,
        FindError::DailyLimit { resets_in: None },
        day(3 * 3600 + 61),
        FindError::Service,
        FindError::NoneFits,
        FindError::Unreadable,
        FindError::Failed,
        FindError::Cancelled,
        FindError::SessionOver,
    ];
    let mut words: Vec<String> = all.iter().map(|e| failure(e, None)).collect();
    assert_eq!(words[7], "no more downloads for 3 h 02 min");
    words.push(failure(
        &FindError::AccountNeeded,
        Some(AccountState::Refused),
    ));
    let count = words.len();
    words.sort();
    words.dedup();
    assert_eq!(words.len(), count);
}

/// A request the core didn't take ends the search shown.
#[test]
fn a_search_refused() {
    let id = FindId(4);
    let mut menu = Menu::open(SessionId(1), None, FindId(1));
    let language = Language::new("eng", None);
    menu.finding = Some(Finding {
        id,
        language: language.clone(),
        step: Step::Searching,
    });
    let request = SubtitlesRequest::Find {
        id,
        session: SessionId(1),
        language,
        content: Content::Full,
    };
    menu.event(SubtitlesEvent::Refused {
        request,
        refusal: Refusal::Backlog,
    });
    assert_eq!(menu.stop(), None);
    assert_eq!(menu.said.as_deref(), Some("Too much at once: try again"));
}

#[test]
fn every_language_has_a_name_of_its_own() {
    let mut names: Vec<String> = LANGUAGES
        .iter()
        .map(|(c, r)| language_name(&Language::new(c, *r)))
        .collect();
    for (name, (code, region)) in names.iter().zip(LANGUAGES) {
        assert!(!name.starts_with(code), "{code} has no name");
        if let Some(r) = region {
            assert!(!name.contains(r), "{code}-{r} has no name");
        }
    }
    names.sort();
    names.dedup();
    assert_eq!(names.len(), LANGUAGES.len());
}
