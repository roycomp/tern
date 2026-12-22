// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Subtitles got online with the whole loop: a UI's request, the search's thread against a
//! provider made up here, the player and its tracks, and what the UI is told, in its order.

use tern_api::playback::tracks::{SubtitleOrigin, SubtitleSelection};
use tern_api::subtitles::{
    Content, FindError, FindId, KeyState, Language, Match, Refusal as FindRefusal, Shown,
    SubtitlesEvent, SubtitlesRequest, Timing,
};

use super::*;
use crate::subtitles::tests::{Provider, Scratch, lines};

/// A rig with the provider `p`, a key set, and a film of `s` playing.
fn playing(s: &Scratch, p: &Provider, key: bool) -> (Rig, SessionId) {
    let mut store = tern_core::store::Store::new();
    if key {
        store.set("library.opensubtitles_key", "inventedKEY");
    }
    let mut r = Rig::new(Options {
        store,
        online: Some(p.config(&s.0)),
        kept: Some(s.0.join("kept")),
        ..Options::default()
    });
    r.ready();
    let session = r.open(s.film());
    r.until("playing", |r| r.shell.sessions.playing());
    (r, session)
}

fn find(id: u64, session: SessionId) -> SubtitlesRequest {
    SubtitlesRequest::Find {
        id: FindId(id),
        session,
        language: Language::new("por", Some("BR")),
        content: Content::ForcedOnly,
    }
}

/// How the search `id` ended, once it has.
fn end_of(r: &Rig, id: u64) -> Option<Result<Shown, FindError>> {
    r.core_events().into_iter().find_map(|e| match e {
        CoreEvent::Subtitles(SubtitlesEvent::Found {
            id: FindId(i),
            result,
            ..
        }) if i == id => Some(result),
        _ => None,
    })
}

/// What the UI is told of subtitles, in order, in short.
fn story(r: &Rig) -> Vec<String> {
    r.core_events()
        .into_iter()
        .filter_map(|e| match e {
            CoreEvent::Subtitles(SubtitlesEvent::Step { step, .. }) => Some(format!("{step:?}")),
            CoreEvent::Subtitles(SubtitlesEvent::Found { result, .. }) => Some(match result {
                Ok(_) => "found".into(),
                Err(e) => format!("{e:?}"),
            }),
            CoreEvent::Playback(PlaybackEvent::SubtitleTracks { tracks, .. }) => {
                Some(format!("{} track(s)", tracks.len()))
            }
            CoreEvent::Playback(PlaybackEvent::Ended { .. }) => Some("ended".into()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_language_picked_shows_its_subtitle() {
    let s = Scratch::new("rig-shows");
    let p = Provider::new(2, lines(20));
    let (mut r, session) = playing(&s, &p, true);
    r.ask(SubtitlesRequest::Offer { id: FindId(1) });
    r.until("the offer", |r| {
        r.core_events().iter().any(|e| {
            matches!(e, CoreEvent::Subtitles(SubtitlesEvent::Offer { offer, .. })
                if offer.key == KeyState::Set)
        })
    });
    assert!(p.asked().is_empty(), "nothing is asked for an offer");
    r.ask(find(2, session));
    r.until("the end", |r| end_of(r, 2).is_some());
    let shown = end_of(&r, 2).expect("an end").expect("shown");
    assert_eq!(
        (shown.matched, shown.timing, shown.left_today),
        (Match::Likely, Timing::NotCompared, Some(4))
    );
    // the track and what shows are told before the search's end
    assert_eq!(
        story(&r),
        [
            "Searching",
            "Downloading",
            "Checking",
            "1 track(s)",
            "found"
        ]
    );
    let events = r.core_events();
    let at = |f: &dyn Fn(&CoreEvent) -> bool| events.iter().rposition(f).expect("told");
    let shows = at(&|e| {
        matches!(e, CoreEvent::Playback(PlaybackEvent::Subtitles { subtitles, .. })
            if subtitles.selection == SubtitleSelection::Track(shown.track))
    });
    let found = at(&|e| matches!(e, CoreEvent::Subtitles(SubtitlesEvent::Found { .. })));
    assert!(shows < found);
    let track = events
        .iter()
        .find_map(|e| match e {
            CoreEvent::Playback(PlaybackEvent::SubtitleTracks { tracks, .. }) => tracks.first(),
            _ => None,
        })
        .expect("a track");
    assert_eq!(track.id, shown.track);
    assert_eq!(track.origin, SubtitleOrigin::Online);
    assert!(track.flags.forced);
    // the title and the size of the file are sent, its name isn't; the film still plays
    assert!(p.asked()[0].contains("query=paper%20boat&"));
    assert_eq!(r.state(), PlayerState::Playing);
    // again: the next best, then none left
    r.ask(find(3, session));
    r.until("the next", |r| end_of(r, 3).is_some());
    assert_ne!(
        end_of(&r, 3).expect("an end").expect("shown").track,
        shown.track
    );
    r.ask(find(4, session));
    r.until("no more", |r| end_of(r, 4).is_some());
    assert_eq!(end_of(&r, 4), Some(Err(FindError::AllTried)));
    // opened again, both are listed without asking anyone
    p.asked();
    r.command(|session| PlaybackRequest::Stop { session });
    r.open(s.film());
    r.until("both listed", |r| {
        r.core_events().iter().any(|e| {
            matches!(e, CoreEvent::Playback(PlaybackEvent::Media { media, .. })
                if media.subtitles.len() == 2)
        })
    });
    assert!(p.asked().is_empty());
}

#[test]
fn a_search_ends_with_its_session() {
    let s = Scratch::new("rig-ends");
    let p = Provider::new(1, lines(20));
    let (go, gate) = mpsc::channel();
    p.set(|p| p.gate = Some(gate));
    let (mut r, session) = playing(&s, &p, true);
    r.ask(find(1, session));
    r.until("asked", |_| {
        !p.0.lock().expect("the provider").asked.is_empty()
    });
    r.command(|session| PlaybackRequest::Stop { session });
    r.until("the end", |r| end_of(r, 1).is_some());
    assert_eq!(end_of(&r, 1), Some(Err(FindError::SessionOver)));
    assert_eq!(story(&r).last().map(String::as_str), Some("SessionOver"));
    assert_eq!(story(&r).iter().filter(|e| *e == "ended").count(), 1);
    for _ in 0..6 {
        let _ = go.send(());
    }
    // a search for the session that is over
    r.ask(find(2, session));
    r.until("refused", |r| {
        r.core_events().iter().any(|e| {
            matches!(e, CoreEvent::Subtitles(SubtitlesEvent::Refused {
                refusal: FindRefusal::NotCurrent, request }) if request.id() == FindId(2))
        })
    });
    assert_eq!(end_of(&r, 2), None);
}

#[test]
fn cancelled_and_refused() {
    let s = Scratch::new("rig-cancel");
    let p = Provider::new(1, lines(20));
    let (_go, gate) = mpsc::channel::<()>();
    p.set(|p| p.gate = Some(gate));
    let (mut r, session) = playing(&s, &p, true);
    r.ask(find(1, session));
    r.ask(SubtitlesRequest::Cancel { id: FindId(1) });
    r.until("the end", |r| end_of(r, 1).is_some());
    assert_eq!(end_of(&r, 1), Some(Err(FindError::Cancelled)));
    r.ask(SubtitlesRequest::Find {
        id: FindId(2),
        session,
        language: Language::new("por", None),
        content: Content::Full,
    });
    r.until("refused", |r| {
        r.core_events().iter().any(|e| {
            matches!(
                e,
                CoreEvent::Subtitles(SubtitlesEvent::Refused {
                    refusal: FindRefusal::NoSuchLanguage,
                    ..
                })
            )
        })
    });
}

#[test]
fn without_a_key_nothing_is_asked() {
    let s = Scratch::new("rig-key");
    let p = Provider::new(1, lines(20));
    let (mut r, session) = playing(&s, &p, false);
    r.ask(SubtitlesRequest::Offer { id: FindId(1) });
    r.ask(find(2, session));
    r.until("the end", |r| end_of(r, 2).is_some());
    assert_eq!(end_of(&r, 2), Some(Err(FindError::NoKey)));
    let offered = r.core_events().iter().any(|e| {
        matches!(e, CoreEvent::Subtitles(SubtitlesEvent::Offer { offer, .. })
            if offer.key == KeyState::Missing)
    });
    assert!(offered);
    assert!(p.asked().is_empty());
}

/// One the player can't show (here, no text renderer): the search says so, and nothing is listed.
#[test]
fn one_the_player_can_t_show_is_told_as_failed() {
    let s = Scratch::new("rig-player");
    let p = Provider::new(1, lines(20));
    let mut store = tern_core::store::Store::new();
    store.set("library.opensubtitles_key", "inventedKEY");
    let mut r = Rig::new(Options {
        store,
        online: Some(p.config(&s.0)),
        ..Options::default()
    });
    r.ready();
    let session = r.open(s.film());
    r.until("playing", |r| r.shell.sessions.playing());
    r.ask(find(1, session));
    r.until("the end", |r| end_of(r, 1).is_some());
    assert_eq!(end_of(&r, 1), Some(Err(FindError::Failed)));
    assert!(!story(&r).iter().any(|e| e.contains("track")));
}
