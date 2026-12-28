// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The chapters' marks on the two seek bars: where they are, when there are none, and that
//! they stay clear of each other and of the fill's end.

use tern_api::playback::status::Chapter;

use super::super::player::{MARK_GAP, MARK_W, chapter_marks};
use super::*;

/// Home playing the fake's film (13 chapters, ten minutes apart; 90 minutes long, so the last
/// four are at its end or past it), 10 minutes in.
fn film() -> Home {
    let mut h = home(10);
    playing(&mut h);
    h
}

fn set(h: &mut Home, starts: &[f64], duration: Option<f64>) {
    let p = h.playing.as_mut().expect("playing");
    let m = p.facts.media.as_deref_mut().expect("the file read");
    m.duration = duration.map(Duration::from_secs_f64);
    m.chapters = starts
        .iter()
        .map(|s| Chapter {
            start: Duration::from_secs_f64(*s),
            title: String::new(),
        })
        .collect();
}

fn marks(h: &Home, w: f32) -> Vec<f32> {
    chapter_marks(h.playing.as_ref().expect("playing"), w, 5.0)
}

#[test]
fn a_mark_is_at_each_chapter_s_start_but_the_file_s_start_and_end() {
    let mut h = film();
    // of the 13: not the one at 0, nor those at 90 minutes and past
    let want: Vec<f32> = (1..9).map(|i| i as f32 * 100.0 - 1.0).collect();
    assert_eq!(marks(&h, 900.0), want);
    // whole pixels, whatever the chapters' times
    set(&mut h, &[0.0, 777.7, 1234.5, 4001.9], Some(5400.0));
    let m = marks(&h, 1648.0);
    assert_eq!(m.len(), 3);
    assert!(m.iter().all(|x| *x == x.round()), "{m:?}");
    // a first chapter that starts late has its mark; one in the bar's round ends none
    set(&mut h, &[300.0, 900.0], Some(5400.0));
    assert_eq!(marks(&h, 900.0), [49.0, 149.0]);
    set(&mut h, &[0.0, 1.0, 2700.0, 5399.0], Some(5400.0));
    assert_eq!(marks(&h, 900.0), [449.0]);
}

#[test]
fn no_marks_with_fewer_than_two_chapters_or_without_a_duration() {
    let mut h = film();
    for (starts, duration) in [
        (&[][..], Some(5400.0)),
        (&[600.0], Some(5400.0)),
        (&[0.0, 600.0, 1200.0], None),
        (&[0.0, 600.0, 1200.0], Some(0.0)),
        (&[0.0, 5400.0, 6000.0], Some(5400.0)),
    ] {
        set(&mut h, starts, duration);
        assert!(marks(&h, 1648.0).is_empty(), "{starts:?} {duration:?}");
    }
    let p = h.playing.as_mut().expect("playing");
    p.facts.media = None;
    assert!(marks(&h, 1648.0).is_empty(), "the file not read yet");
}

#[test]
fn chapters_that_would_run_together_leave_marks_out() {
    let mut h = film();
    let all: Vec<f64> = (0..999).map(|i| f64::from(i) * 5400.0 / 999.0).collect();
    set(&mut h, &all, Some(5400.0));
    for w in [1648.0, 1400.0] {
        let m = marks(&h, w);
        assert!(m.len() > 50 && m.len() <= (w / MARK_GAP) as usize, "{w}");
        assert!(m.windows(2).all(|p| p[1] - p[0] >= MARK_GAP), "{m:?}");
        assert!(m.iter().all(|x| *x >= 5.0 && x + MARK_W <= w - 5.0));
    }
    // a few close together among others: the first of them, the others all
    set(
        &mut h,
        &[0.0, 600.0, 605.0, 605.0, 610.0, 3000.0],
        Some(5400.0),
    );
    assert_eq!(marks(&h, 900.0), [99.0, 499.0]);
}

/// The marks drawn, and where the bar they are on and its fill are: `[x, y, w, h]`.
fn drawn(h: &Home, f: &Fonts, now: Duration) -> (Vec<Shape>, [f32; 4], [f32; 4]) {
    let mut v = View::new(h);
    v.sync(h, now);
    v.settle();
    let s = scene(h, &v, f, now, Transfer::Pq);
    let marks: Vec<Shape> = s
        .shapes()
        .filter(|s| s.kind == Kind::Fill && s.w == MARK_W)
        .copied()
        .collect();
    let at = |s: &Shape| [s.x, s.y, s.w, s.h];
    let track = s
        .shapes()
        .find(|s| s.kind == Kind::Glass && s.h <= 12.0)
        .expect("a seek bar");
    let fill = s
        .shapes()
        .find(|s| s.kind == Kind::Fill && s.color == WHITE && s.y == track.y)
        .expect("its fill");
    (marks, at(track), at(fill))
}

#[test]
fn both_bars_have_the_marks_dark_on_the_fill_light_past_it_none_at_its_end() {
    let f = fonts();
    let mut h = film();
    h.key(Key::Select, false, NOW);
    // 45 minutes in, on the overlay's bar; then the thin one's, an hour and ten seconds in
    let stand = |h: &mut Home, at: u64, now: Duration| {
        let session = SessionId(1);
        let progress = tern_api::playback::status::Progress {
            state: tern_api::playback::status::PlayState::Playing,
            position: Duration::from_secs(at),
            at: tern_api::playback::status::Monotonic::from_duration(now),
            advancing: false,
            chapter: None,
            counters: Default::default(),
            av_offset_micros: 0,
        };
        h.on_playback(PlaybackEvent::Progress { session, progress }, now);
    };
    let check = |marks: &[Shape], track: [f32; 4], fill: [f32; 4], n: usize| {
        assert_eq!(marks.len(), n);
        let end = fill[0] + fill[2];
        for m in marks {
            assert_eq!((m.y, m.h), (track[1], track[3]), "the bar's height");
            assert!(m.x == m.x.round() && m.radius == 0.0);
            assert!(
                m.x + m.w <= end - 5.0 || m.x >= end,
                "clear of {end}: {m:?}"
            );
            // dark over the white, light over the rest
            let dark = m.color[0] < 0.1 && m.color[3] > 0.5;
            let light = m.color[0] > 0.7;
            assert!(if m.x < end { dark } else { light }, "{m:?}");
        }
    };
    stand(&mut h, 2700, NOW);
    let (marks, track, fill) = drawn(&h, &f, NOW);
    assert_eq!(track[2], VIEW_W - 2.0 * MARGIN - 80.0);
    check(&marks, track, fill, 8);
    let later = NOW + crate::player::OVERLAY_FOR * 2;
    let mut h = film();
    h.tick(later);
    stand(&mut h, 3600, later);
    h.key(Key::Right, false, later);
    let (marks, track, fill) = drawn(&h, &f, later);
    assert_eq!(track[2], 1400.0, "the thin bar");
    // the seventh chapter's start is where the fill ends, all but 10 s: no mark there
    check(&marks, track, fill, 7);
    // Up lands on the next chapter's start: the fill's end is its sign, the others stay
    h.key(Key::Up, false, later);
    let (marks, track, fill) = drawn(&h, &f, later);
    check(&marks, track, fill, 7);
    assert!((fill[2] - 1400.0 * 4200.0 / 5400.0).abs() < 0.5);
}

#[test]
fn a_film_without_chapters_draws_no_mark() {
    let f = fonts();
    let mut h = film();
    set(&mut h, &[], Some(5400.0));
    h.key(Key::Select, false, NOW);
    let (marks, _, _) = drawn(&h, &f, NOW);
    assert!(marks.is_empty());
}
