// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Subtitles got online, from the player's list to the subtitle on the screen, against the
//! fake core's search (which asks no provider).

use tern_api::subtitles::{Content, FindId, LANGUAGES, Refusal, Step, Timing};

use super::super::online::{LIKELY_FOR, Wanted, words as said};
use super::*;

const NO_WAIT: Duration = Duration::from_millis(1);

/// `name` playing on a box with a key, the subtitles' list open.
fn listed(name: &str) -> Rig {
    let mut r = Rig::playing(name);
    r.set("library.opensubtitles_key", "invented-key-123");
    open_list(&mut r);
    r
}

/// The overlay up without a pause, the subtitles' list open.
fn open_list(r: &mut Rig) {
    r.key(Key::Info);
    r.key(Key::Right);
    assert_eq!(r.p.control, Control::Subtitles);
    r.key(Key::Select);
    assert_eq!(kind(r), Some(ListKind::Subtitles));
}

/// The same, on to the languages.
fn at_languages(name: &str) -> Rig {
    let mut r = listed(name);
    to_more(&mut r);
    r.key(Key::Select);
    assert_eq!(kind(&r), Some(ListKind::Languages));
    r
}

/// Up to the first row, then two Downs: "Get more subs…", wherever the list opened.
fn to_more(r: &mut Rig) {
    for _ in 0..r.p.items(ListKind::Subtitles).len() {
        r.held(Key::Up);
    }
    r.key(Key::Down);
    r.key(Key::Down);
    assert_eq!(focused_label(r), said::GET_MORE);
}

fn kind(r: &Rig) -> Option<ListKind> {
    r.p.popup.map(|p| p.kind)
}

fn focused(r: &Rig) -> Option<Item> {
    let p = r.p.popup?;
    r.p.items(p.kind).into_iter().nth(p.focus)
}

fn focused_label(r: &Rig) -> String {
    focused(r).map(|i| i.label).unwrap_or_default()
}

/// The searches asked, in order: the language's tag and the kind.
fn finds(r: &Rig) -> Vec<(String, Content)> {
    r.online
        .iter()
        .filter_map(|q| match q {
            SubtitlesRequest::Find {
                language, content, ..
            } => Some((language.tag(), *content)),
            SubtitlesRequest::Offer { .. } | SubtitlesRequest::Cancel { .. } => None,
        })
        .collect()
}

fn found(r: &mut Rig, matched: Match, timing: Timing, left: Option<u32>) {
    let e = r.core.subtitles_found(matched, timing, left);
    r.deliver(e);
}

fn fails(r: &mut Rig, e: FindError) {
    let e = r.core.subtitles_mut().fail(e);
    r.deliver(e);
}

fn says(r: &Rig) -> (String, String) {
    r.p.list_words(ListKind::Getting).expect("a page")
}

#[test]
fn a_film_without_subtitles_gets_some_with_ok_three_times() {
    let mut r = Rig::playing(FILM);
    r.set("library.opensubtitles_key", "invented-key-123");
    assert!(
        r.p.facts
            .media
            .as_ref()
            .is_some_and(|m| m.subtitles.is_empty())
    );
    r.key(Key::Info);
    assert_eq!(r.p.controls(), Control::ALL, "Subtitles though it has none");
    r.key(Key::Right);
    r.key(Key::Select);
    let labels: Vec<String> =
        r.p.items(ListKind::Subtitles)
            .into_iter()
            .map(|i| i.label)
            .collect();
    assert_eq!(labels, ["Off", "Forced only", said::GET_MORE]);
    assert_eq!(focused_label(&r), said::GET_MORE, "nothing else to choose");
    assert!(finds(&r).is_empty(), "nothing asked online yet");
    r.key(Key::Select);
    assert_eq!(focused_label(&r), "English");
    assert!(finds(&r).is_empty(), "nor by the languages");
    r.key(Key::Select);
    assert_eq!(finds(&r), [("eng".to_string(), Content::Full)]);
    assert_eq!(says(&r).0, "Searching\u{2026}");
    assert_eq!(r.p.list_title(ListKind::Getting), "English");
    // playing on meanwhile, the steps told
    assert_eq!(r.p.phase, PlayState::Playing);
    for (step, words) in [
        (Step::Downloading, "Downloading\u{2026}"),
        (Step::Checking, "Checking that it fits\u{2026}"),
    ] {
        let e = r.core.subtitles_mut().step(step);
        r.deliver(e);
        assert_eq!(says(&r).0, words);
    }
    r.wait(OVERLAY_FOR * 2);
    assert!(r.p.overlay_visible(r.now), "the panel stays meanwhile");
    // sure of the match: the panel goes, a message says it, the subtitle is on
    found(&mut r, Match::ThisFile, Timing::InTime, Some(4));
    assert_eq!(kind(&r), None);
    assert!(r.p.overlay_visible(r.now));
    assert_eq!(
        r.toasts.last().map(String::as_str),
        Some("Subtitles on, made for this file")
    );
    let items = r.p.items(ListKind::Subtitles);
    let on = items.iter().position(|i| i.current);
    assert_eq!(on, Some(3), "after the rows every film has: {items:?}");
    assert_eq!(items[3].label, "English");
    assert!(items[3].detail.starts_with("Got online"), "{items:?}");
    assert_eq!(r.asked.iter().filter(|q| pauses(q)).count(), 0);
}

fn pauses(q: &PlaybackRequest) -> bool {
    matches!(q, PlaybackRequest::Pause { .. })
}

#[test]
fn the_list_tells_the_files_own_those_beside_it_and_those_got_online_apart() {
    let mut r = listed(TRACKS);
    let e = r.core.subtitles_found(Match::Likely, Timing::InTime, None);
    assert!(e.is_empty(), "no search runs");
    to_more(&mut r);
    r.key(Key::Select);
    r.key(Key::Up);
    r.key(Key::Select);
    r.key(Key::Down);
    r.key(Key::Select);
    found(&mut r, Match::SameRelease, Timing::NotCompared, None);
    if let Some(m) = r.p.facts.media.as_deref_mut() {
        m.subtitles[0].origin = tern_api::playback::tracks::SubtitleOrigin::Beside;
    }
    let items = r.p.items(ListKind::Subtitles);
    let details: Vec<&str> = items.iter().map(|i| i.detail.as_str()).collect();
    assert!(details[3].contains("beside"), "{details:?}");
    assert!(!details[4].contains("online") && !details[4].contains("beside"));
    let last = &items[items.len() - 1];
    assert!(
        last.detail
            .starts_with("Got online \u{b7} forced \u{b7} Some.Film"),
        "{}",
        last.detail
    );
    // the menu's own order: Off, Forced only, Get more subs…, the tracks
    let first: Vec<Pick> = items.iter().take(3).map(|i| i.pick).collect();
    assert_eq!(
        first,
        [Pick::SubtitlesOff, Pick::SubtitlesForced, Pick::GetMore]
    );
}

#[test]
fn the_languages_are_the_users_first_then_by_name_the_switch_over_them() {
    let mut r = listed(FILM);
    r.set("player.subtitle_language", "por");
    r.set("player.audio_language", "jpn,por");
    // the offer is asked as the list opens
    r.key(Key::Back);
    r.key(Key::Select);
    r.key(Key::Select);
    let items = r.p.items(ListKind::Languages);
    assert_eq!(items.len(), 1 + LANGUAGES.len());
    assert_eq!(items[0].switch, Some(false));
    let names: Vec<&str> = items[1..].iter().map(|i| i.label.as_str()).collect();
    assert_eq!(
        names[..4],
        [
            "Portuguese (Brazil)",
            "Portuguese (Portugal)",
            "Japanese",
            "Afrikaans"
        ]
    );
    assert!(names[3..].is_sorted(), "{names:?}");
    assert_eq!(r.p.popup.map(|p| p.focus), Some(1));
    // Back returns to the list, on the row they came from; Back again closes it
    r.key(Key::Back);
    assert_eq!(kind(&r), Some(ListKind::Subtitles));
    assert_eq!(focused_label(&r), said::GET_MORE);
    r.key(Key::Back);
    assert_eq!(kind(&r), None);
}

#[test]
fn the_likeliest_language_is_the_last_got_then_the_users_then_the_titles() {
    let open = |wanted: Wanted, preferred: Option<&str>| {
        let mut r = Rig::playing(FILM);
        r.set("library.opensubtitles_key", "invented-key-123");
        if let Some(p) = preferred {
            r.set("player.subtitle_language", p);
        }
        r.p.online.wanted = wanted;
        open_list(&mut r);
        r.key(Key::Select);
        (focused_label(&r), r.p.popup.map(|p| p.focus))
    };
    let titles = |t: &str| Wanted {
        last: None,
        titles: t.to_string(),
    };
    // no language set: the titles', first of the languages; its variant; English without
    assert_eq!(
        open(titles("ja-JP"), None),
        ("Japanese".to_string(), Some(1))
    );
    assert_eq!(open(titles("pt-PT"), None).0, "Portuguese (Portugal)");
    assert_eq!(open(titles("es"), None).0, "Spanish");
    assert_eq!(open(titles("xx-XX"), None).0, "English");
    assert_eq!(open(titles(""), None).0, "English");
    // the user's, whatever the titles' are; of its variants, the titles'
    assert_eq!(open(titles("en-US"), Some("fra")).0, "French");
    assert_eq!(
        open(titles("pt-PT"), Some("por")),
        ("Portuguese (Portugal)".to_string(), Some(2))
    );
    // the one last got over both, the user's still first in the list
    let last = Wanted {
        last: Some(Language::new("ita", None)),
        titles: "en-US".into(),
    };
    assert_eq!(open(last, Some("fra")), ("Italian".to_string(), Some(2)));
}

#[test]
fn the_switch_asks_for_the_forced_ones_only() {
    let mut r = at_languages(FILM);
    r.key(Key::Up);
    assert_eq!(focused(&r).and_then(|i| i.switch), Some(false));
    r.key(Key::Select);
    assert_eq!(focused(&r).and_then(|i| i.switch), Some(true));
    assert_eq!(kind(&r), Some(ListKind::Languages), "the list stays");
    r.key(Key::Down);
    r.key(Key::Select);
    assert_eq!(finds(&r), [("eng".to_string(), Content::ForcedOnly)]);
    assert_eq!(r.p.list_title(ListKind::Getting), "English, forced only");
    fails(&mut r, FindError::NothingFound);
    let (head, more) = says(&r);
    assert!(head.contains("forced") && more.contains("Forced only off"));
    // Another language: the languages, on the one tried, the switch as it was
    r.key(Key::Select);
    assert_eq!(focused_label(&r), "English");
    assert_eq!(r.p.items(ListKind::Languages)[0].switch, Some(true));
}

#[test]
fn back_cancels_a_search_and_nothing_else_does() {
    let mut r = at_languages(FILM);
    r.key(Key::Select);
    for k in [Key::Up, Key::Down, Key::Left, Key::Right, Key::Select] {
        r.key(k);
        assert_eq!(kind(&r), Some(ListKind::Getting), "{k:?}");
    }
    assert!(r.core.subtitles().running().is_some());
    r.key(Key::SkipForward);
    assert_eq!(r.seeks(), [60_000], "the film's keys still act");
    r.key(Key::Back);
    assert!(r.core.subtitles().running().is_none());
    assert_eq!(kind(&r), Some(ListKind::Languages));
    assert_eq!(focused_label(&r), "English");
    assert!(r.toasts.is_empty(), "nothing said of what was asked for");
    // another language now
    r.key(Key::Down);
    r.key(Key::Select);
    assert_eq!(finds(&r).len(), 2);
    // cancelled as it was found: the subtitle is on, so that is said
    let e = r
        .core
        .subtitles_found(Match::SameRelease, Timing::InTime, None);
    let out = r.p.key(Key::Back, false, r.now);
    assert!(matches!(
        out.subtitles.as_slice(),
        [SubtitlesRequest::Cancel { .. }]
    ));
    r.deliver(e);
    assert_eq!(
        r.toasts.last().map(String::as_str),
        Some("Subtitles on, made for this release")
    );
    assert_eq!(
        kind(&r),
        Some(ListKind::Languages),
        "where the person is now"
    );
}

#[test]
fn a_likely_match_says_so_and_the_same_language_gets_the_next() {
    let mut r = at_languages(FILM);
    r.key(Key::Select);
    found(&mut r, Match::Likely, Timing::NotCompared, Some(3));
    assert!(r.toasts.is_empty());
    let (head, more) = says(&r);
    assert!(head.contains("likely"), "{head}");
    assert!(more.contains("out of sync"), "{more}");
    assert!(!more.contains("again"), "Get another is under it: {more}");
    let labels: Vec<String> =
        r.p.items(ListKind::Getting)
            .into_iter()
            .map(|i| i.label)
            .collect();
    assert_eq!(labels, ["Keep it", "Get another"]);
    // Get another: the same search again
    r.key(Key::Down);
    r.key(Key::Select);
    assert_eq!(finds(&r), vec![("eng".to_string(), Content::Full); 2]);
    found(&mut r, Match::Likely, Timing::InTime, Some(0));
    assert!(says(&r).1.contains("No more downloads today"));
    // Keep it: the panel goes; the list, then the languages, say what another press does
    r.key(Key::Select);
    assert_eq!(kind(&r), None);
    r.key(Key::Select);
    assert_eq!(focused(&r).map(|i| i.current), Some(true));
    to_more(&mut r);
    r.key(Key::Select);
    let english = focused(&r).expect("a language");
    assert_eq!(
        (english.label.as_str(), english.detail.as_str()),
        ("English", said::GETS_ANOTHER)
    );
    // the forced ones are others: none got yet
    r.p.online.toggle_forced();
    assert_eq!(focused(&r).map(|i| i.detail), Some(String::new()));
}

#[test]
fn the_likely_words_go_by_themselves_and_a_key_keeps_them() {
    let mut r = at_languages(FILM);
    r.key(Key::Select);
    found(&mut r, Match::Likely, Timing::NotCompared, None);
    r.wait(LIKELY_FOR - Duration::from_secs(1));
    assert_eq!(kind(&r), Some(ListKind::Getting));
    for k in [Key::Down, Key::Up, Key::Info, Key::FastForward, Key::Red] {
        r.key(k);
        r.wait(LIKELY_FOR - Duration::from_secs(1));
        assert_eq!(kind(&r), Some(ListKind::Getting), "{k:?} starts it over");
    }
    let until = r.p.next_deadline(r.now).expect("a deadline");
    assert!(until <= r.now + Duration::from_secs(1));
    r.wait(Duration::from_secs(1) + NO_WAIT);
    assert_eq!(kind(&r), None);
    assert!(r.p.overlay_visible(r.now), "the overlay after its own time");
    r.wait(OVERLAY_FOR + NO_WAIT);
    assert!(!r.p.shows(r.now));
    // Back does too
    let mut r = at_languages(FILM);
    r.key(Key::Select);
    found(&mut r, Match::Likely, Timing::NotCompared, None);
    r.key(Key::Back);
    assert_eq!(kind(&r), None);
}

#[test]
fn every_failure_says_why_and_what_to_do() {
    let limit = FindError::DailyLimit {
        resets_in: Some(Duration::from_secs(3 * 3600 + 20 * 60)),
    };
    for (e, head, more, first) in [
        (
            FindError::KeyRefused,
            "refused the key",
            "Settings >",
            "Close",
        ),
        (
            FindError::AccountNeeded,
            "account is needed",
            "user name and password",
            "Close",
        ),
        (
            FindError::NoNetwork,
            "can't be reached",
            "internet",
            "Try again",
        ),
        (
            FindError::NothingFound,
            "None in English",
            "for this film",
            "Another language",
        ),
        (
            FindError::AllTried,
            "No others in English",
            "was tried",
            "Another language",
        ),
        (limit, "No more downloads", "in 3 h 20 min", "Close"),
        (
            FindError::DailyLimit { resets_in: None },
            "No more downloads",
            "tomorrow",
            "Close",
        ),
        (
            FindError::Service,
            "isn't working",
            "few minutes",
            "Try again",
        ),
        (
            FindError::NoneFits,
            "None of those fitted",
            "others to try",
            "Try the next ones",
        ),
        (
            FindError::Unreadable,
            "couldn't be read",
            "share",
            "Try again",
        ),
        (
            FindError::Failed,
            "Couldn't show it",
            "downloaded",
            "Try again",
        ),
    ] {
        let mut r = at_languages(FILM);
        r.key(Key::Select);
        fails(&mut r, e);
        let (h, m) = says(&r);
        assert!(h.contains(head), "{e:?}: {h}");
        assert!(m.contains(more), "{e:?}: {m}");
        assert_eq!(focused_label(&r), first, "{e:?}");
        assert!(r.toasts.is_empty(), "the panel says it");
        assert_eq!(r.p.phase, PlayState::Playing);
        // it stays until it is answered; Back: the languages, on the one tried
        r.wait(LIKELY_FOR * 3);
        assert_eq!(kind(&r), Some(ListKind::Getting));
        r.key(Key::Back);
        assert_eq!(focused_label(&r), "English", "{e:?}");
        // what the first item does
        r.key(Key::Select);
        fails(&mut r, e);
        let asked = finds(&r).len();
        r.key(Key::Select);
        match first {
            "Close" => assert_eq!(kind(&r), None),
            "Another language" => assert_eq!(kind(&r), Some(ListKind::Languages)),
            _ => {
                assert_eq!(finds(&r).len(), asked + 1);
                assert_eq!(says(&r).0, "Searching\u{2026}");
            }
        }
    }
}

#[test]
fn without_a_key_the_row_and_the_panel_say_what_is_missing() {
    let mut r = Rig::playing(FILM);
    open_list(&mut r);
    let row = focused(&r).expect("the row");
    assert_eq!(row.label, said::GET_MORE);
    assert!(row.detail.contains("Needs a free"), "{}", row.detail);
    r.key(Key::Select);
    let (head, more) = says(&r);
    assert!(head.contains("key is needed"));
    assert!(more.contains("Settings > Media > Library") && more.contains("phone"));
    assert_eq!(r.p.list_title(ListKind::Getting), said::GET_MORE_TITLE);
    assert!(finds(&r).is_empty(), "nothing asked");
    r.key(Key::Back);
    assert_eq!(focused_label(&r), said::GET_MORE);
    // the key refused: said in the row, the languages open (the core tries it again)
    let mut r = listed(FILM);
    r.core.subtitles_mut().refuse_key(true);
    r.key(Key::Back);
    r.key(Key::Select);
    assert!(focused(&r).is_some_and(|i| i.detail.contains("refused the key")));
    r.key(Key::Select);
    assert_eq!(kind(&r), Some(ListKind::Languages));
}

#[test]
fn an_account_refused_is_told_from_one_that_is_missing() {
    let mut r = at_languages(FILM);
    r.set("library.opensubtitles_user", "someone");
    r.set("library.opensubtitles_password", "invented");
    r.core.subtitles_mut().refuse_account(true);
    r.key(Key::Select);
    // the offer asked after the failure says that the account was refused
    fails(&mut r, FindError::AccountNeeded);
    assert!(says(&r).0.contains("refused the account"), "{:?}", says(&r));
    let mut r = at_languages(FILM);
    r.key(Key::Select);
    let limit = FindError::DailyLimit {
        resets_in: Some(Duration::from_secs(600)),
    };
    fails(&mut r, limit);
    assert!(says(&r).1.contains("account set the limit is higher"));
}

#[test]
fn a_request_the_core_did_not_take_is_said() {
    let mut r = at_languages(FILM);
    let refused = |r: &mut Rig, refusal| {
        let request = r.online.last().cloned().expect("asked");
        r.deliver(vec![CoreEvent::Subtitles(SubtitlesEvent::Refused {
            request,
            refusal,
        })]);
    };
    r.key(Key::Select);
    refused(&mut r, Refusal::Backlog);
    assert_eq!(says(&r).0, "Tern is busy");
    r.key(Key::Select);
    assert_eq!(finds(&r).len(), 2, "Try again");
    refused(&mut r, Refusal::NoSuchLanguage);
    assert!(says(&r).1.contains("can't be searched in English"));
    r.key(Key::Select);
    r.key(Key::Select);
    refused(&mut r, Refusal::NotCurrent);
    assert_eq!(kind(&r), None, "that file has ended");
    // the offer that never came: the row asks again, and says so when that doesn't come
    let mut r = listed(FILM);
    r.p.online = Online::new(S1);
    let out = r.p.key(Key::Select, false, r.now);
    let [SubtitlesRequest::Offer { id }] = out.subtitles.as_slice() else {
        panic!("{out:?}");
    };
    let id = *id;
    let out = r.p.on_subtitles(
        SubtitlesEvent::Refused {
            request: SubtitlesRequest::Offer { id },
            refusal: Refusal::Backlog,
        },
        r.now,
    );
    assert!(out.toast.is_some_and(|t| t.contains("busy")));
    // chosen before the offer came: the languages open with it
    r.key(Key::Select);
    assert_eq!(kind(&r), Some(ListKind::Languages));
}

#[test]
fn an_old_search_s_news_changes_nothing_and_a_file_s_end_ends_it() {
    let mut r = at_languages(FILM);
    r.key(Key::Select);
    let before = (r.p.popup, r.p.online.page);
    let old = |id| {
        vec![
            CoreEvent::Subtitles(SubtitlesEvent::Step {
                id,
                step: Step::Checking,
            }),
            CoreEvent::Subtitles(SubtitlesEvent::Found {
                id,
                session: S1,
                result: Err(FindError::Service),
            }),
        ]
    };
    r.deliver(old(FindId(7)));
    assert_eq!((r.p.popup, r.p.online.page), before);
    // the ids of one file are never another's
    let mut two = Online::new(SessionId(2));
    let mut one = Online::new(SessionId(1));
    assert_ne!(one.ask_offer().id(), two.ask_offer().id());
    // Stop while it searches: the file ends, and the search with it
    r.key(Key::Stop);
    assert!(r.ended && r.core.subtitles().running().is_none());
}
