// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The lists' scroll bars laid out at 1920x1080: over no words, drawn only beside a list that
//! doesn't fit, the one focus on the screen while they have it, and no capture made for them.

use super::super::scrollbar::{DRAWN, Place};
use super::*;
use crate::shot::bars::{List, long};

const LISTS: [List; 10] = [
    List::Movies,
    List::Episodes,
    List::Browser,
    List::Search,
    List::Settings,
    List::Zones,
    List::Subtitles,
    List::Languages,
    List::Seasons,
    List::Versions,
];

/// The frame, and where the bars in it are.
fn drawn(h: &Home, f: &Fonts, now: Duration) -> (Scene, Vec<Place>) {
    let mut v = View::new(h);
    v.sync(h, now);
    v.settle();
    DRAWN.with(|d| d.borrow_mut().clear());
    let s = scene(h, &v, f, now, Transfer::Sdr);
    (s, DRAWN.with(|d| d.borrow().clone()))
}

fn meet(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

/// Nothing written lies under or over the bar: neither in the panel it is in nor, for one
/// beside its list, anywhere in the frame.
fn over_no_words(s: &Scene, at: &Place, what: &str) {
    let b = at.bounds();
    assert!(b[0] >= 0.0 && b[0] + b[2] <= VIEW_W, "{what}: {b:?}");
    assert!(b[1] >= 0.0 && b[1] + b[3] <= VIEW_H, "{what}: {b:?}");
    let holds = |g: &Shape| {
        g.kind == Kind::Glass
            && g.w > 200.0
            && meet([g.x, g.y, g.w, g.h], [at.rest_x, at.y, 1.0, at.h])
    };
    let from = s.layers.iter().rposition(|l| l.shapes.iter().any(holds));
    for l in &s.layers[from.unwrap_or(0)..] {
        for g in &l.glyphs {
            let [_, _, _, a] = g.color;
            let hidden = a * l.alpha < 0.01;
            assert!(
                hidden || !meet(b, [g.x, g.y, g.w, g.h]),
                "{what}: a letter at {} {} in {b:?}",
                g.x,
                g.y
            );
        }
    }
}

/// The focus' lenses outside the bars.
fn lenses(s: &Scene, bars: &[Place]) -> usize {
    s.layers
        .iter()
        .filter(|l| l.alpha > 0.5)
        .flat_map(|l| &l.shapes)
        .filter(|g| g.kind == Kind::Glass && g.a > 0.5 && g.opacity > 0.5)
        .filter(|g| g.w > 20.0 || !bars.iter().any(|b| meet(b.bounds(), [g.x, g.y, g.w, g.h])))
        .count()
}

#[test]
fn a_bar_covers_no_words_at_rest_with_the_focus_and_after_every_page() {
    let f = fonts();
    for list in LISTS {
        let (mut h, now) = long(list);
        let (s, bars) = drawn(&h, &f, now);
        // Settings' column of sections has one too, over its own list
        let n = if list == List::Settings || list == List::Zones {
            2
        } else {
            1
        };
        assert_eq!(bars.len(), n, "{list:?} at rest");
        for b in &bars {
            over_no_words(&s, b, &format!("{list:?} at rest"));
        }
        for _ in 0..12 {
            if h.bar_on().is_some() {
                break;
            }
            h.key(Key::Right, false, now);
        }
        assert!(h.bar_on().is_some(), "{list:?}");
        for page in 0..20 {
            let (s, bars) = drawn(&h, &f, now);
            assert_eq!(bars.len(), n, "{list:?}");
            for b in &bars {
                over_no_words(&s, b, &format!("{list:?} {page} pages down"));
            }
            h.key(Key::Down, false, now);
        }
    }
}

#[test]
fn a_bar_has_the_only_lens_of_its_list_and_makes_no_capture() {
    let f = fonts();
    for list in LISTS {
        let (mut h, now) = long(list);
        let grid = matches!(list, List::Movies | List::Browser | List::Search);
        for _ in 0..12 {
            if h.at_right_edge_of_its_list() {
                break;
            }
            h.key(Key::Right, false, now);
        }
        let (rest, at) = drawn(&h, &f, now);
        h.key(Key::Right, false, now);
        assert!(h.bar_on().is_some(), "{list:?}");
        let (lit, _) = drawn(&h, &f, now);
        if grid {
            assert!(focused_art(&rest).is_some(), "{list:?}: a grown tile");
            assert!(focused_art(&lit).is_none(), "{list:?}: none grown");
        } else {
            assert_eq!(
                lenses(&lit, &at) + 1,
                lenses(&rest, &at),
                "{list:?}: its row's lens is gone"
            );
        }
        // the thumb's own glass samples nothing beneath it
        let thumb: Vec<&Shape> = lit
            .shapes()
            .filter(|g| g.kind == Kind::Glass && g.w < 20.0)
            .filter(|g| at.iter().any(|b| meet(b.bounds(), [g.x, g.y, g.w, g.h])))
            .collect();
        assert_eq!(thumb.len(), 1, "{list:?}");
        assert!(thumb.iter().all(|g| g.b == 1.0), "{list:?}");
        let captures = |s: &Scene| crate::levels::plan(s).captures.len();
        assert!(captures(&lit) <= captures(&rest), "{list:?}");
    }
}

#[test]
fn a_list_that_fits_draws_no_bar_and_one_row_more_does() {
    let f = fonts();
    for list in LISTS {
        let (mut h, now) = long(list);
        let set = |h: &mut Home, n: usize| match list {
            List::Movies => {
                if let Some(a) = h.all.as_mut() {
                    a.items.truncate(n);
                    a.focus = 0;
                }
            }
            List::Episodes => {
                if let Some(s) = h.show.as_mut().and_then(|v| v.seasons.first_mut()) {
                    s.episodes.truncate(n);
                }
            }
            List::Browser => {
                if let Some(l) = h.browser.as_mut().and_then(|b| b.levels.last_mut()) {
                    l.entries.truncate(n);
                    l.focus = 0;
                }
            }
            List::Search => h.search.entries.truncate(n),
            List::Seasons => {
                if let Some(p) = h.requests.pick.as_mut() {
                    p.rows.truncate(n);
                }
            }
            List::Versions => {
                if let Some(p) = h.versions.as_mut() {
                    p.versions.truncate(n);
                }
            }
            List::Settings | List::Zones | List::Subtitles | List::Languages => {}
        };
        let Some(id) = h.list_with_keys() else {
            panic!("{list:?}: the keys are in it");
        };
        let long_one = super::super::list_extent(&h, id).map_or(0, |e| e.len());
        // the fewest rows that don't fit, found by taking them away
        let mut n = match list {
            List::Movies => 64,
            List::Browser => 43,
            List::Search => 18,
            List::Episodes | List::Seasons | List::Versions => long_one,
            List::Settings | List::Zones | List::Subtitles | List::Languages => continue,
        };
        let mut fewest = n;
        loop {
            set(&mut h, n);
            h.settle_lists();
            let e = super::super::list_extent(&h, id);
            let scrolls = e.is_some_and(|e| e.scrolls());
            let (_, bars) = drawn(&h, &f, now);
            assert_eq!(!bars.is_empty(), scrolls, "{list:?} with {n}");
            if !scrolls {
                break;
            }
            fewest = n;
            n -= 1;
        }
        // one more than fit whole: a row of seven films, three of five folders, the
        // library's three results in their row, four episodes, seven seasons, eight versions
        let want = match list {
            List::Movies => 8,
            List::Browser => 16,
            List::Search => 4,
            List::Episodes => 5,
            List::Seasons => 8,
            List::Versions => 9,
            List::Settings | List::Zones | List::Subtitles | List::Languages => continue,
        };
        assert_eq!(fewest, want, "{list:?}");
    }
}

#[test]
fn settings_rows_bar_gives_way_to_a_list_over_them_and_its_note_says_the_keys() {
    let f = fonts();
    let (mut h, now) = long(List::Settings);
    let note = super::super::settings_pane::BAR_NOTE;
    assert!(!said(&h, &f).iter().any(|s| s == note));
    h.key(Key::Right, false, now);
    assert!(h.bar_on().is_some());
    assert!(said(&h, &f).iter().any(|s| s == note));
    h.key(Key::Left, false, now);
    assert!(!said(&h, &f).iter().any(|s| s == note));
    // the rows' and the column's; a pick list that fits: only the column's
    let (_, bars) = drawn(&h, &f, now);
    assert_eq!(bars.len(), 2);
    h.key(Key::Select, false, now);
    if h.settings.popup.is_some() {
        let fits = h
            .settings
            .popup_list()
            .is_some_and(|l| !super::super::settings_pane::popup_extent(&l).scrolls());
        let (_, bars) = drawn(&h, &f, now);
        assert_eq!(bars.len(), if fits { 1 } else { 2 });
    }
}
