// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The subtitles' panel laid out: the list with "Get more subs…", the languages (all of
//! them), how a search goes and went, with the longest words there are.

use tern_api::playback::tracks::{SubtitleOrigin, SubtitleTrack};
use tern_api::subtitles::{
    AccountState, Content, FindError, KeyState, Language, Offer, Step, SubtitlesEvent,
    SubtitlesRequest, Timing, languages,
};

use super::super::player::{POP_MAX, Panel, SAID_LINES, popup_place};
use super::*;
use crate::player::online::{Page, Trouble};
use crate::player::{ListKind, Player, Popup};

/// Home with the fake's film (no subtitles) paused, a key set and the languages offered.
fn film(preferred: &[&str]) -> Home {
    let mut h = home(10);
    paused(&mut h);
    offer(&mut h, preferred, KeyState::Set, AccountState::None);
    h
}

fn offer(h: &mut Home, preferred: &[&str], key: KeyState, account: AccountState) {
    let p = h.playing.as_mut().expect("playing");
    let SubtitlesRequest::Offer { id } = p.online.ask_offer() else {
        panic!("an offer asked");
    };
    let wanted: Vec<String> = preferred.iter().map(|c| c.to_string()).collect();
    let (languages, preferred) = languages(&wanted);
    let offer = Offer {
        key,
        account,
        languages,
        preferred,
    };
    h.on_subtitles(SubtitlesEvent::Offer { id, offer }, NOW);
}

fn player(h: &Home) -> &Player {
    h.playing.as_ref().expect("playing")
}

/// The panel's rectangle as laid out, checked: inside the frame, over the controls, clear of
/// the logo at the top left, and nothing of it past its sides.
fn checked(h: &Home, f: &Fonts) -> [f32; 4] {
    let p = player(h);
    let q = p.popup.expect("a list open");
    let n = p.items(q.kind).len();
    let ([x, y, w, hh], _) = popup_place(f, p, q, n);
    assert!(x >= MARGIN && x + w <= VIEW_W - MARGIN);
    assert!(y >= MARGIN, "{y}");
    assert!(y + hh < Panel::of(p.heading.line.is_some()).controls_y);
    let [lx, _, lw, _] = super::super::player::LOGO_BOX;
    assert!(x > lx + lw, "beside the logo");
    let s = scene(h, &settled(h), f, NOW, Transfer::Sdr);
    let l = s.layers.last().expect("the list's layer");
    for g in &l.glyphs {
        assert_eq!((g.x, g.y), (g.x.round(), g.y.round()), "whole pixels");
        assert!(g.x >= x && g.x + g.w <= x + w - 10.0, "{g:?} in {x} {w}");
        assert!(g.y >= y && g.y + g.h <= y + hh, "{g:?} in {y} {hh}");
    }
    for sh in l.shapes.iter().filter(|s| s.kind != Kind::Shadow) {
        assert!(sh.x >= x && sh.x + sh.w <= x + w + 0.01, "{sh:?}");
        assert!(sh.y >= y && sh.y + sh.h <= y + hh + 0.01, "{sh:?}");
    }
    [x, y, w, hh]
}

#[test]
fn a_film_without_subtitles_has_its_three_rows() {
    let f = fonts();
    let mut h = film(&[]);
    h.key(Key::Right, false, NOW);
    h.key(Key::Select, false, NOW);
    let p = player(&h);
    assert_eq!(
        p.popup.map(|q| (q.kind, q.focus)),
        Some((ListKind::Subtitles, 2))
    );
    let [_, _, _, hh] = checked(&h, &f);
    // the title's band, three rows, the padding
    assert_eq!(hh, 56.0 + 3.0 * 74.0 + 20.0);
}

#[test]
fn every_language_shows_whole_as_the_list_scrolls_through_them() {
    let f = fonts();
    let mut h = film(&["por", "zho", "spa"]);
    h.key(Key::Right, false, NOW);
    h.key(Key::Select, false, NOW);
    h.key(Key::Select, false, NOW);
    let n = player(&h).items(ListKind::Languages).len();
    assert!(n > 60, "{n}");
    // every name uncut, its line under it too (with a subtitle got in each)
    let room = 660.0 - 58.0 - 30.0;
    for i in player(&h).items(ListKind::Languages) {
        assert_eq!(f.fit(Face::Body, &i.label, room), i.label);
    }
    assert!(f.measure(Face::Small, crate::player::online::words::GETS_ANOTHER) <= room);
    // held Down to the last: the focus in the window at each step, drawn whole
    let mut v = settled(&h);
    let mut place = None;
    for at in 1..=n {
        let q = player(&h).popup.expect("open");
        assert_eq!(q.focus, at.min(n - 1));
        v.sync(&h, NOW);
        v.settle();
        let first = v.play.pop_scroll.value;
        let focus = q.focus as f32;
        assert!(focus >= first && focus < first + POP_MAX as f32);
        let here = checked(&h, &f);
        assert_eq!(*place.get_or_insert(here), here, "the panel stays put");
        h.key(Key::Down, true, NOW);
    }
}

#[test]
fn long_track_names_are_cut_inside_the_list_and_the_switch_keeps_clear_of_its_words() {
    let f = fonts();
    let mut h = film(&["eng"]);
    let long = "Some.Film.With.A.Very.Long.Name.Indeed.2020.2160p.UHD.BluRay.REMUX.HDR.HEVC.\
                TrueHD.7.1.Atmos-GROUPNAME";
    let tracks: Vec<SubtitleTrack> = tern_api::playback::fake::sample_media("Clip 1080p.mkv")
        .subtitles
        .into_iter()
        .cycle()
        .take(9)
        .enumerate()
        .map(|(i, t)| SubtitleTrack {
            title: long.to_string(),
            language: if i % 2 == 0 {
                "a-language-tag-no-one-has-a-name-for-and-longer-than-the-row-is".to_string()
            } else {
                "por-BR".to_string()
            },
            language_code: None,
            origin: [
                SubtitleOrigin::Stream,
                SubtitleOrigin::Beside,
                SubtitleOrigin::Online,
            ][i % 3],
            ..t
        })
        .collect();
    let session = SessionId(1);
    h.on_playback(PlaybackEvent::SubtitleTracks { session, tracks }, NOW);
    h.key(Key::Right, false, NOW);
    h.key(Key::Select, false, NOW);
    for _ in 0..12 {
        checked(&h, &f);
        h.key(Key::Down, true, NOW);
    }
    // on the last row: the languages; the switch's words end before the switch
    h.key(Key::Select, false, NOW);
    let [x, _, w, _] = checked(&h, &f);
    let switch = player(&h).items(ListKind::Languages).remove(0);
    assert!(switch.switch.is_some());
    let words = f
        .measure(Face::Body, &switch.label)
        .max(f.measure(Face::Small, &switch.detail));
    assert!(x + 58.0 + words < x + w - 36.0 - 64.0);
}

/// Every way a search shows, but the languages'.
fn pages() -> Vec<Page> {
    let hour = Duration::from_secs(3600);
    let mut out: Vec<Page> = [Step::Searching, Step::Downloading, Step::Checking]
        .into_iter()
        .map(Page::Working)
        .collect();
    out.extend(
        [
            FindError::NoKey,
            FindError::KeyRefused,
            FindError::AccountNeeded,
            FindError::NoNetwork,
            FindError::NothingFound,
            FindError::AllTried,
            FindError::DailyLimit { resets_in: None },
            FindError::DailyLimit {
                resets_in: Some(23 * hour + Duration::from_secs(59 * 60)),
            },
            FindError::Service,
            FindError::NoneFits,
            FindError::Unreadable,
            FindError::Failed,
        ]
        .map(|e| Page::Trouble(Trouble::Find(e))),
    );
    out.extend([
        Page::Trouble(Trouble::Busy),
        Page::Trouble(Trouble::NoSuchLanguage),
    ]);
    for timing in [
        Timing::NotCompared,
        Timing::InTime,
        Timing::Corrected {
            shift_millis: -1_200,
            rate: true,
        },
    ] {
        out.push(Page::Likely {
            timing,
            left_today: Some(120),
        });
    }
    out
}

#[test]
fn everything_a_search_says_shows_whole_in_every_language() {
    let f = fonts();
    let mut most = 0;
    for account in [AccountState::None, AccountState::Set, AccountState::Refused] {
        let mut h = film(&[]);
        offer(&mut h, &[], KeyState::Set, account);
        for content in [Content::Full, Content::ForcedOnly] {
            for (code, region) in tern_api::subtitles::LANGUAGES {
                let p = h.playing.as_mut().expect("playing");
                p.online.content = content;
                p.online.find(Language::new(code, region));
                for page in pages() {
                    let p = h.playing.as_mut().expect("playing");
                    p.online.page = page;
                    let q = Popup {
                        kind: ListKind::Getting,
                        focus: 0,
                    };
                    p.popup = Some(q);
                    let n = p.items(q.kind).len();
                    let (_, said) = popup_place(&f, p, q, n);
                    let said = said.expect("words");
                    let (head, more) = p.list_words(q.kind).expect("words");
                    assert_eq!(said.head, head, "cut");
                    assert_eq!(said.lines.join(" "), more, "cut");
                    most = most.max(said.lines.len());
                    let title = p.list_title(q.kind);
                    assert_eq!(f.fit(Face::Small, &title, 600.0), title, "cut");
                }
            }
        }
        // one language drawn, each page in the panel
        for page in pages() {
            h.playing.as_mut().expect("playing").online.page = page;
            checked(&h, &f);
        }
    }
    assert!(most <= SAID_LINES);
}

#[test]
fn the_notes_of_the_subtitles_settings_show_whole() {
    let f = fonts();
    let h = home(4);
    let snap = &h.settings.snap;
    for key in [
        "player.subtitles",
        "library.opensubtitles_key",
        "library.opensubtitles_user",
        "library.opensubtitles_password",
    ] {
        let note = crate::settings::words::note(snap.get(key).expect(key), snap);
        // as the line under the rows shows it: in one line, else in smaller type on two
        let room = super::super::settings_pane::LIST_W - 40.0;
        let lines = f.wrap(Face::Small, &note, room, 2);
        assert_eq!(lines.join(" "), note, "{key} is cut");
    }
}

#[test]
fn the_messages_a_match_shows_keep_clear_of_the_logo() {
    use crate::player::online::words::shown;
    use tern_api::subtitles::Match;
    let f = fonts();
    let [lx, _, lw, _] = super::super::player::LOGO_BOX;
    for m in [Match::Likely, Match::SameRelease, Match::ThisFile] {
        for t in [
            Timing::NotCompared,
            Timing::InTime,
            Timing::Corrected {
                shift_millis: 1,
                rate: false,
            },
        ] {
            let w = f.measure(Face::Body, shown(m, t)) + 72.0;
            assert!((VIEW_W - w) * 0.5 > lx + lw, "{m:?} {t:?}: {w}");
        }
    }
}

#[test]
fn over_video_the_subtitles_panel_only_fades_too() {
    let f = fonts();
    let mut h = film(&["eng"]);
    let mut v = settled(&h);
    let mut t = NOW;
    let find = |h: &Home| h.playing.as_ref().map(|p| p.popup.map(|q| q.kind));
    // the list, the languages, the switch, a search, its cancel
    for k in [
        Key::Right,
        Key::Select,
        Key::Select,
        Key::Up,
        Key::Select,
        Key::Down,
        Key::Select,
        Key::Back,
    ] {
        let before = places(&scene(&h, &v, &f, NOW, Transfer::Sdr));
        h.key(k, false, NOW);
        v.sync(&h, NOW);
        let mut mids = Vec::new();
        for ms in [16u64, 33, 66, 120] {
            t += Duration::from_millis(ms);
            v.step(t);
            mids.push(places(&scene(&h, &v, &f, NOW, Transfer::Sdr)));
        }
        t += Duration::from_secs(3);
        v.step(t);
        let after = places(&scene(&h, &v, &f, NOW, Transfer::Sdr));
        for (shapes, glyphs) in mids {
            for s in &shapes {
                assert!(before.0.contains(s) || after.0.contains(s), "{k:?}: {s}");
            }
            for g in &glyphs {
                assert!(before.1.contains(g) || after.1.contains(g), "{k:?}: {g:?}");
            }
        }
    }
    assert_eq!(find(&h), Some(Some(ListKind::Languages)));
}
