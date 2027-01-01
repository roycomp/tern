// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The clock bar's circles (docs/ui/design.md, "Scanning and downloading").

use super::*;
use crate::busy::{AFTER, LINGER};
use tern_api::library::ScanCounts;

fn counts(done: u32) -> ScanCounts {
    ScanCounts {
        places: 4,
        places_done: done,
        ..ScanCounts::default()
    }
}

/// The clock bar's glass and the circles on it.
fn bar_of(h: &Home, v: &View, f: &Fonts, now: Duration) -> (Shape, Vec<Shape>) {
    let s = scene(h, v, f, now, Transfer::Sdr);
    let all = || s.layers.iter().flat_map(|l| &l.shapes).copied();
    let glass = all()
        .filter(|x| x.kind == Kind::Glass && x.y == BAR_TOP)
        .max_by(|a, b| a.x.total_cmp(&b.x))
        .expect("its glass");
    (glass, all().filter(|x| x.kind == Kind::Ring).collect())
}

#[test]
fn the_clock_bar_opens_for_a_scan_and_closes_after_it() {
    let f = fonts();
    let mut h = crate::testing::home_with(3, 3);
    h.wall = Some(21 * 3600 + 5 * 60);
    let mut v = View::new(&h);
    let mut now = Duration::from_secs(1);
    v.sync(&h, now);
    v.settle();
    v.step(now);
    let (shut, none) = bar_of(&h, &v, &f, now);
    assert!(none.is_empty() && !v.animating());
    // not before it has lasted
    h.scanning(counts(1), now);
    v.sync(&h, now);
    assert!(!v.animating());
    assert!(h.next_deadline(now).is_some_and(|t| t <= now + AFTER));
    now += AFTER;
    assert!(h.tick(now).0);
    v.sync(&h, now);
    assert!(v.animating());
    v.settle();
    let (open, one) = bar_of(&h, &v, &f, now);
    assert_eq!(one.len(), 1);
    assert_eq!(open.x + open.w, shut.x + shut.w, "its right end stays");
    assert_eq!(shut.x - open.x, RING + RING_GAP);
    assert!(one[0].x > open.x + 20.0 && one[0].a == 0.25);
    // the arrival notice never lies under it, at its widest
    let notice = notice_rect(&f, 300.0, false);
    assert!(notice[0] + notice[2] < open.x - RING);
    // done: full a moment, then the bar as it was
    h.scanned(counts(4), now);
    v.sync(&h, now);
    v.settle();
    assert_eq!(bar_of(&h, &v, &f, now).1[0].a, 1.0);
    now += LINGER;
    h.tick(now);
    v.sync(&h, now);
    v.settle();
    let (after, none) = bar_of(&h, &v, &f, now);
    assert!(none.is_empty() && after == shut);
}

#[test]
fn a_scan_moves_nothing_where_the_clock_bar_isn_t() {
    let mut h = crate::testing::home_with(3, 3);
    let mut now = Duration::from_secs(1);
    h.overlay = Some(crate::home::Overlay::Settings);
    let mut v = View::new(&h);
    v.sync(&h, now);
    v.settle();
    for done in 0..4 {
        h.scanning(counts(done), now);
        h.tick(now);
        v.sync(&h, now);
        assert!(!v.animating(), "{done}");
        now += AFTER;
    }
    // there as it stands once Settings closes
    h.overlay = None;
    v.sync(&h, now);
    assert_eq!((v.busy[1].value, v.busy_done[1].value), (1.0, 0.75));
}

/// Without a time of day (the clock not set yet) a circle stands in the room made for it: inside
/// the glass, clear of the first item.
#[test]
fn a_circle_without_the_time_keeps_off_the_items() {
    let f = fonts();
    let mut h = crate::testing::home_with(3, 3);
    h.wall = None;
    let mut v = View::new(&h);
    let now = Duration::from_secs(1);
    v.sync(&h, now);
    v.settle();
    let (shut, _) = bar_of(&h, &v, &f, now);
    h.scanning(counts(1), now);
    h.tick(now + AFTER);
    v.sync(&h, now + AFTER);
    v.settle();
    let (open, one) = bar_of(&h, &v, &f, now + AFTER);
    assert_eq!(one.len(), 1);
    assert!(one[0].x >= open.x + BAR_PAD - 1.0, "inside the glass");
    assert!(one[0].x + one[0].w <= shut.x + 1.0, "clear of the items");
}
