// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The scroll bar of every list that has one, by the keys: reached, moved, left, and the
//! list changed under it. The lists are the pictures' (`crate::shot`), made too long to fit.

use std::time::Duration;

use tern_api::input::Key;
use tern_api::library as lib;
use tern_api::playback::{PlaybackEvent, SessionId, fake::sample_media};

use super::*;
use crate::layout::list_extent;
use crate::player::ListKind;
use crate::scrollbar::{Extent, ListId};
use crate::shot::bars::{List, long};
use crate::testing::films;

const LISTS: [(List, ListId); 10] = [
    (List::Movies, ListId::Full),
    (List::Episodes, ListId::Episodes),
    (List::Browser, ListId::Browser),
    (List::Search, ListId::Search),
    (List::Settings, ListId::SetRows),
    (List::Zones, ListId::SetPopup),
    (List::Subtitles, ListId::Player(ListKind::Subtitles)),
    (List::Languages, ListId::Player(ListKind::Languages)),
    (List::Seasons, ListId::Seasons),
    (List::Versions, ListId::Versions),
];

fn extent(h: &Home, id: ListId) -> Extent {
    match list_extent(h, id) {
        Some(e) => e,
        None => panic!("{id:?} is open"),
    }
}

/// The rows in sight: the first and the last.
fn sight(h: &Home, id: ListId) -> (usize, usize) {
    match extent(h, id).sight(h.list_scroll(id)) {
        Some(s) => s,
        None => panic!("{id:?} shows no row"),
    }
}

/// The list, its focus where Right leads nowhere further in it: its bar not reached yet.
fn at_the_edge(list: List, id: ListId) -> (Home, Duration) {
    let (mut h, now) = long(list);
    assert_eq!(h.list_with_keys(), Some(id), "{list:?}: the keys are in it");
    assert!(extent(&h, id).scrolls(), "{list:?} is too long to fit");
    for _ in 0..12 {
        // a held key stops at the edge, short of the bar
        if h.at_right_edge(id) {
            break;
        }
        h.key(Key::Right, true, now);
        assert_eq!(h.bar_on(), None, "{list:?}: a held Right goes no further");
    }
    assert!(h.at_right_edge(id), "{list:?}");
    (h, now)
}

fn on_the_bar(list: List, id: ListId) -> (Home, Duration) {
    let (mut h, now) = at_the_edge(list, id);
    assert_eq!(h.key(Key::Right, false, now), Vec::new(), "{list:?}");
    assert!(h.on_bar(id), "{list:?}: Right goes onto the bar");
    (h, now)
}

#[test]
fn right_reaches_every_long_list_s_bar_and_left_back_and_ok_return_to_where_it_was() {
    for (list, id) in LISTS {
        for leave in [Key::Left, Key::Back, Key::Select, Key::Exit] {
            let (mut h, now) = at_the_edge(list, id);
            let (at, scroll) = (h.list_item(id), h.list_scroll(id));
            // held at the edge it neither reaches the bar nor closes the list
            h.key(Key::Right, true, now);
            assert_eq!(
                (h.bar_on(), h.list_with_keys()),
                (None, Some(id)),
                "{list:?}"
            );
            h.key(Key::Right, false, now);
            assert!(h.on_bar(id), "{list:?}");
            assert_eq!(h.list_item(id), at, "{list:?}: nothing moves yet");
            assert_eq!(h.list_scroll(id), scroll, "{list:?}");
            // Right leads nowhere further; a held key doesn't leave
            h.key(Key::Right, false, now);
            h.key(leave, true, now);
            assert!(h.on_bar(id), "{list:?} {leave:?}");
            let asked = h.key(leave, false, now);
            assert_eq!(
                asked,
                Vec::new(),
                "{list:?} {leave:?}: only the focus moves"
            );
            assert_eq!(h.bar_on(), None, "{list:?} {leave:?}");
            assert_eq!(
                h.list_with_keys(),
                Some(id),
                "{list:?} {leave:?}: still open"
            );
            assert_eq!(h.list_item(id), at, "{list:?} {leave:?}");
            assert_eq!(h.list_scroll(id), scroll, "{list:?} {leave:?}");
        }
    }
}

#[test]
fn a_page_on_every_bar_keeps_the_last_row_in_sight_and_stops_at_the_ends() {
    for (list, id) in LISTS {
        for repeat in [false, true] {
            let (mut h, now) = on_the_bar(list, id);
            let e = extent(&h, id);
            // to the top first (some open scrolled); Up there stays on the bar
            for _ in 0..200 {
                h.key(Key::Up, repeat, now);
                assert!(h.on_bar(id), "{list:?}");
            }
            assert_eq!(h.list_scroll(id), 0.0, "{list:?}: at the top");
            let mut pages = 0;
            loop {
                let (_, last) = sight(&h, id);
                let was = h.list_scroll(id);
                assert_eq!(h.key(Key::Down, repeat, now), Vec::new());
                assert!(h.on_bar(id), "{list:?}");
                let to = h.list_scroll(id);
                if to == was {
                    break;
                }
                assert!(to > was, "{list:?}");
                let (first, _) = sight(&h, id);
                // the last one in sight is the first now, but for the list's end
                assert!(first == last || (to == e.end && first < last), "{list:?}");
                // the focus went along: left now, the list stays where it is
                let (row, col) = h.bars.from();
                h.bars.leave();
                let (at, stays) = (h.list_at(id).0, h.list_scroll(id));
                assert!(e.in_sight(at, to), "{list:?}: the focus in sight");
                assert!((stays - to).abs() < 0.01, "{list:?}: {stays} from {to}");
                h.bars.enter(id, row, col);
                pages += 1;
                assert!(pages < 200, "{list:?} never ends");
            }
            assert!(pages > 0, "{list:?}");
            assert_eq!(h.list_scroll(id), e.end, "{list:?}: at the end");
            assert_eq!(sight(&h, id).1, e.len() - 1, "{list:?}: the last in sight");
            // and up the same way
            let (first, _) = sight(&h, id);
            h.key(Key::Up, repeat, now);
            let (_, last) = sight(&h, id);
            assert!(
                last == first || h.list_scroll(id) == 0.0,
                "{list:?}: {last} was {first}"
            );
        }
    }
}

/// The rows a press moves each list by, page after page from the top, as the design's table
/// has them (docs/ui/design.md, "Scroll bars"); the page that reaches the end left out.
#[test]
fn a_press_moves_each_list_as_far_as_the_design_says() {
    for (list, id) in LISTS {
        let (mut h, now) = on_the_bar(list, id);
        for _ in 0..200 {
            h.key(Key::Up, true, now);
        }
        let end = extent(&h, id).end;
        let mut moved = Vec::new();
        loop {
            let (first, _) = sight(&h, id);
            h.key(Key::Down, false, now);
            if h.list_scroll(id) >= end {
                break;
            }
            moved.push(sight(&h, id).0 - first);
        }
        let as_said = match list {
            List::Movies => moved.iter().all(|n| *n == 1),
            List::Search => moved.iter().all(|n| (1..=2).contains(n)),
            List::Browser => moved.iter().all(|n| *n == 3),
            List::Episodes => moved.iter().all(|n| *n == 4),
            List::Zones | List::Versions => moved.iter().all(|n| *n == 7),
            List::Subtitles | List::Languages => moved.iter().all(|n| *n == 5),
            List::Seasons => moved.iter().all(|n| *n == 6),
            // rows and headings differ in height
            List::Settings => moved.iter().all(|n| *n > 5),
        };
        assert!(as_said, "{list:?}: {moved:?}");
    }
}

#[test]
fn a_grid_s_bar_is_reached_from_a_short_last_row_too_and_keeps_the_column() {
    // Movies' 64 films in sevens: one in the last row
    let (mut h, now) = long(List::Movies);
    h.list_to(ListId::Full, 0, 0);
    for _ in 0..5 {
        h.key(Key::Right, false, now);
    }
    assert_eq!((h.list_at(ListId::Full), h.bar_on()), ((0, 5), None));
    for _ in 0..9 {
        h.key(Key::Down, false, now);
    }
    assert_eq!(h.list_item(ListId::Full), 63, "the last row's only film");
    h.key(Key::Right, false, now);
    assert!(h.on_bar(ListId::Full));
    // the way back goes to the column it came from, or the row's last
    h.key(Key::Up, false, now);
    h.key(Key::Left, false, now);
    assert_eq!(h.list_at(ListId::Full).1, 0);
    // from the last column: kept through a page down and one up
    let (mut h, now) = on_the_bar(List::Movies, ListId::Full);
    h.list_to(ListId::Full, 0, 6);
    h.key(Key::Left, false, now);
    h.key(Key::Right, false, now);
    h.key(Key::Down, false, now);
    h.key(Key::Down, false, now);
    assert_eq!(h.list_at(ListId::Full).1, 6);
    h.key(Key::Up, false, now);
    h.key(Key::Up, false, now);
    h.key(Key::Left, false, now);
    assert_eq!(h.list_at(ListId::Full), (0, 6));
    // at the end only the short row's film would be nearer than the row above's column
    let (mut h, now) = on_the_bar(List::Movies, ListId::Full);
    for _ in 0..20 {
        h.key(Key::Down, true, now);
    }
    h.key(Key::Left, false, now);
    let e = extent(&h, ListId::Full);
    assert!(e.in_sight(h.list_at(ListId::Full).0, h.list_scroll(ListId::Full)));
    // the folder browser's and Search's grids: not from inside a row
    for (list, id) in [
        (List::Browser, ListId::Browser),
        (List::Search, ListId::Search),
    ] {
        let (mut h, now) = long(list);
        h.list_to(id, 0, 0);
        h.key(Key::Right, false, now);
        assert_eq!(h.bar_on(), None, "{list:?}: the next tile first");
        assert_eq!(h.list_at(id).1, 1, "{list:?}");
    }
}

#[test]
fn the_page_keys_leave_the_bar_and_do_what_they_do_and_other_keys_do_nothing() {
    for key in [Key::PageDown, Key::ChannelDown] {
        let (mut on, now) = on_the_bar(List::Movies, ListId::Full);
        let (mut off, _) = at_the_edge(List::Movies, ListId::Full);
        on.key(key, false, now);
        off.key(key, false, now);
        assert_eq!(on.bar_on(), None);
        assert_eq!(on.list_item(ListId::Full), off.list_item(ListId::Full));
        assert!(on.list_at(ListId::Full).0 > 1, "more than the bar's page");
    }
    for (list, id) in LISTS {
        if matches!(id, ListId::Player(_)) {
            continue;
        }
        for key in [Key::Menu, Key::Info, Key::Play, Key::Red, Key::Audio] {
            let (mut h, now) = on_the_bar(list, id);
            assert_eq!(h.key(key, false, now), Vec::new(), "{list:?} {key:?}");
            assert!(h.on_bar(id), "{list:?} {key:?}");
        }
    }
    // a file's transport keys keep their meaning, the bar the focus
    let id = ListId::Player(ListKind::Subtitles);
    let (mut h, now) = on_the_bar(List::Subtitles, id);
    let asked = h.key(Key::PlayPause, false, now);
    assert!(
        asked.iter().any(|a| matches!(a, Action::Playback(_))),
        "{asked:?}"
    );
}

#[test]
fn a_list_that_fits_has_no_bar_and_right_does_what_it_did() {
    // the full list: a last tile leads nowhere
    let (mut h, now) = long(List::Movies);
    if let Some(a) = h.all.as_mut() {
        a.items.truncate(7);
        a.focus = 0;
    }
    for _ in 0..9 {
        h.key(Key::Right, false, now);
    }
    assert_eq!((h.list_item(ListId::Full), h.bar_on()), (6, None));
    // an episode's options open to the right again
    let (mut h, now) = long(List::Episodes);
    if let Some(s) = h.show.as_mut().and_then(|v| v.seasons.first_mut()) {
        s.episodes.truncate(3);
    }
    h.list_to(ListId::Episodes, 0, 0);
    h.key(Key::Right, false, now);
    assert_eq!(h.bar_on(), None);
    assert!(h.show.as_ref().is_some_and(|v| v.menu.is_some()));
    // the seasons close, the versions stay as they are
    let (mut h, now) = long(List::Seasons);
    if let Some(p) = h.requests.pick.as_mut() {
        p.rows.truncate(4);
    }
    h.key(Key::Right, false, now);
    assert!(h.bar_on().is_none() && h.requests.pick.is_none());
    // a subtitle list of four closes
    let id = ListId::Player(ListKind::Subtitles);
    let (mut h, now) = long(List::Subtitles);
    assert_eq!(h.list_with_keys(), Some(id));
    subtitles(&mut h, 1, now);
    h.key(Key::Right, false, now);
    assert_eq!((h.bar_on(), h.list_with_keys()), (None, None));
}

/// The film's subtitles, `n` of them now.
fn subtitles(h: &mut Home, n: usize, now: Duration) {
    let all = sample_media("Clip 1080p.mkv").subtitles;
    let tracks = all.into_iter().cycle().take(n).collect();
    let session = SessionId(1);
    h.on_playback(PlaybackEvent::SubtitleTracks { session, tracks }, now);
}

#[test]
fn an_episode_s_options_are_left_and_menu_with_a_bar_at_its_right() {
    for key in [Key::Left, Key::Menu] {
        let (mut h, now) = long(List::Episodes);
        h.key(key, false, now);
        assert!(h.show.as_ref().is_some_and(|v| v.menu.is_some()), "{key:?}");
        assert_eq!(h.list_with_keys(), None, "the options have the keys");
        // and Right in them never reaches the bar beneath
        h.key(Key::Right, false, now);
        assert_eq!(h.bar_on(), None);
    }
    // Up at the top stays on the bar, the seasons above not reached
    let (mut h, now) = on_the_bar(List::Episodes, ListId::Episodes);
    h.key(Key::Up, false, now);
    assert!(h.on_bar(ListId::Episodes));
    assert!(
        h.show
            .as_ref()
            .is_some_and(|v| !v.chooser && v.menu.is_none())
    );
}

#[test]
fn the_time_zone_s_regions_have_the_bar_at_right_and_ok_enters_one() {
    let (mut h, now) = long(List::Zones);
    h.key(Key::Back, false, now);
    let title = |h: &Home| h.settings.popup_list().map(|l| l.title);
    assert_eq!(title(&h).as_deref(), Some("Time zone"));
    assert!(extent(&h, ListId::SetPopup).scrolls());
    let at = h.list_item(ListId::SetPopup);
    h.key(Key::Right, false, now);
    assert!(h.on_bar(ListId::SetPopup), "the bar, not the region");
    assert_eq!(title(&h).as_deref(), Some("Time zone"));
    // OK on the bar goes back to the list, OK again enters
    h.key(Key::Select, false, now);
    assert_eq!(h.list_item(ListId::SetPopup), at);
    assert_eq!(title(&h).as_deref(), Some("Time zone"));
    h.key(Key::Select, false, now);
    assert_eq!(title(&h).as_deref(), Some("Time zone: Europe"));
}

#[test]
fn settings_column_is_never_on_a_bar_and_its_rows_keep_theirs() {
    let (mut h, now) = on_the_bar(List::Settings, ListId::SetRows);
    h.key(Key::Down, false, now);
    h.key(Key::Down, false, now);
    let scroll = h.list_scroll(ListId::SetRows);
    assert!(scroll > 0.0);
    // Left: the rows; Left again: the column; Right: into the rows, never past
    h.key(Key::Left, false, now);
    assert_eq!(h.settings.pane, crate::settings::Pane::Rows);
    assert_eq!(h.list_scroll(ListId::SetRows), scroll);
    let row = h.settings.row;
    h.key(Key::Left, false, now);
    assert_eq!(h.settings.pane, crate::settings::Pane::Sections);
    assert_eq!(h.list_with_keys(), None);
    h.key(Key::Right, false, now);
    assert_eq!(h.bar_on(), None);
    assert_eq!(
        (h.settings.pane, h.settings.row),
        (crate::settings::Pane::Rows, row)
    );
    // adjusting a slider, Right is the slider's
    h.settings.adjust = true;
    assert_eq!(h.list_with_keys(), None);
}

#[test]
fn a_digit_on_search_s_bar_types() {
    let (mut h, now) = on_the_bar(List::Search, ListId::Search);
    let typed = h.search.text();
    if let Some(k) = Key::number(7) {
        h.key(k, false, now);
    }
    assert_eq!(h.bar_on(), None);
    assert_ne!(h.search.text(), typed);
}

#[test]
fn a_list_that_changes_under_its_bar_keeps_it_or_has_the_focus_back() {
    // fewer films, still too many: the bar stays, the list no further than its end
    let (mut h, now) = on_the_bar(List::Movies, ListId::Full);
    for _ in 0..20 {
        h.key(Key::Down, true, now);
    }
    let sort = h.all.as_ref().map(|a| a.sort);
    let answer = |h: &mut Home, n: usize| {
        let list = lib::List {
            items: films(1, n),
            truncated: false,
        };
        if let Some(sort) = sort {
            h.all_answered(Kind::Films, sort, Ok(list));
        }
        h.settle_lists();
    };
    answer(&mut h, 30);
    assert!(h.on_bar(ListId::Full));
    let e = extent(&h, ListId::Full);
    assert!(h.list_scroll(ListId::Full) <= e.end);
    assert!(h.list_item(ListId::Full) < 30);
    // a handful: no bar any more, the focus on one of them
    answer(&mut h, 5);
    assert_eq!(h.bar_on(), None);
    assert_eq!(h.list_with_keys(), Some(ListId::Full));
    assert!(h.list_item(ListId::Full) < 5);
    assert_eq!(h.list_scroll(ListId::Full), 0.0);

    // episodes removed one after another under it
    let (mut h, now) = on_the_bar(List::Episodes, ListId::Episodes);
    h.key(Key::Down, false, now);
    if let Some(s) = h.show.as_mut().and_then(|v| v.seasons.first_mut()) {
        s.episodes.truncate(4);
    }
    h.settle_lists();
    assert_eq!(h.bar_on(), None);
    assert_eq!(h.list_scroll(ListId::Episodes), 0.0);

    // the subtitles told again, fewer; then the file ends
    let id = ListId::Player(ListKind::Subtitles);
    let (mut h, now) = on_the_bar(List::Subtitles, id);
    subtitles(&mut h, 30, now);
    h.settle_lists();
    assert!(h.on_bar(id));
    subtitles(&mut h, 1, now);
    h.settle_lists();
    assert_eq!((h.bar_on(), h.list_with_keys()), (None, Some(id)));
    let (mut h, _) = on_the_bar(List::Subtitles, id);
    h.playing = None;
    h.settle_lists();
    assert_eq!(h.bar_on(), None);

    // the search answered with less
    let (mut h, _) = on_the_bar(List::Search, ListId::Search);
    h.search.entries.truncate(3);
    h.settle_lists();
    assert_eq!(h.bar_on(), None);
}

#[test]
fn a_list_the_bar_moved_stays_there_until_the_focus_needs_it_moved() {
    // Movies' focus rule puts the focused row at one height: after the bar the list keeps
    // where it was left while the focus moves within the row
    let (mut h, now) = on_the_bar(List::Movies, ListId::Full);
    h.key(Key::Down, false, now);
    h.key(Key::Down, false, now);
    h.key(Key::Left, false, now);
    let s = h.list_scroll(ListId::Full);
    h.key(Key::Left, false, now);
    assert_eq!(h.list_scroll(ListId::Full), s);
    // back to the top by the list's own keys, it is as if no bar had moved it
    for _ in 0..8 {
        if h.list_at(ListId::Full).0 == 0 {
            break;
        }
        h.key(Key::Up, false, now);
    }
    assert_eq!(h.list_scroll(ListId::Full), 0.0);
    assert_eq!(h.bars.held(ListId::Full), None, "nothing kept");
}

#[test]
fn every_key_is_safe_on_every_bar() {
    let keys = [
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::Select,
        Key::Back,
        Key::Exit,
        Key::PageUp,
        Key::PageDown,
        Key::ChannelUp,
        Key::ChannelDown,
        Key::Play,
        Key::PlayPause,
        Key::Stop,
        Key::FastForward,
        Key::SkipBackward,
        Key::Menu,
        Key::Info,
        Key::Subtitle,
        Key::Audio,
    ];
    for (list, id) in LISTS {
        for a in keys {
            let (mut h, now) = on_the_bar(list, id);
            for b in [a, Key::Right, Key::Down, a, Key::Up] {
                h.key(b, false, now);
                h.key(b, true, now);
                if let Some(on) = h.bar_on() {
                    assert_eq!(h.list_with_keys(), Some(on), "{list:?} {a:?}");
                    assert!(extent(&h, on).scrolls(), "{list:?} {a:?}");
                }
            }
        }
    }
}
