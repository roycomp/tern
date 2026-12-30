// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What an episode offers over the video, laid out: the button and the card at the bottom
//! right, inside the frame, clear of the thin bar, with the longest names, and only fading.

use tern_api::library::{Artwork, Marks, PictureId};

use super::super::player::{
    CARD_STILL, Part, card_place, card_still, card_words, skip_place, skip_word,
};
use super::*;
use crate::player::Offer;
use crate::player::upnext::OFFER_READY;
use crate::view::UpNext;

const fn s(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// The fake's file as `playing` has it: 10:00 of 1:30:00 at `NOW`; an intro a minute on, the
/// credits 90 s before the end.
const INTRO: (Duration, Duration) = (s(660), s(700));
const CREDITS: Duration = s(5400 - 90);

fn next() -> lib::Item {
    let mut i = crate::testing::episode(12, 7, 3);
    i.artwork = Some(Box::new(Artwork {
        still: Some(PictureId(54)),
        backdrop: Some(PictureId(12)),
        ..Artwork::default()
    }));
    i
}

/// Home with an episode playing that has these marks; when it is at `at` in the file.
fn episode() -> Home {
    let mut h = home(10);
    playing(&mut h);
    let marks = Marks {
        intro: Some(INTRO),
        credits: Some(CREDITS),
        next: Some(next()),
    };
    assert!(h.library_marks(SessionId(1), Box::new(marks)));
    h
}

/// The time the file is at `at`.
fn when(at: Duration) -> Duration {
    NOW + at - s(600)
}

fn offer(h: &Home, now: Duration) -> Option<Offer> {
    h.playing.as_ref().expect("playing").offer(now)
}

/// Home's view at `now`, at rest.
fn at_rest(h: &mut Home, now: Duration) -> View {
    h.tick(now);
    let mut v = View::new(h);
    v.sync(h, now);
    v.settle();
    v
}

fn apart(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] + a[2] <= b[0] || b[0] + b[2] <= a[0] || a[1] + a[3] <= b[1] || b[1] + b[3] <= a[1]
}

#[test]
fn the_offers_stand_at_the_bottom_right_clear_of_the_thin_bar() {
    let f = fonts();
    for (at, place) in [(s(670), skip_place(&f)), (CREDITS + s(5), card_place())] {
        let [x, y, w, h] = place;
        assert!((x + w - (VIEW_W - MARGIN)).abs() < 0.01 && x > VIEW_W * 0.5);
        assert!(y > VIEW_H * 0.5 && y + h < VIEW_H - 56.0);
        // a skip that stays in it: the bar and the offer both up
        let mut home = episode();
        let now = when(at);
        home.tick(now);
        home.key(Key::Right, false, now);
        assert!(offer(&home, now).is_some());
        let v = at_rest(&mut home, now);
        let s = scene(&home, &v, &f, now, Transfer::Sdr);
        assert_eq!(s.layers.len(), 2, "the bar and the offer");
        let (bar, offered) = (&s.layers[0], &s.layers[1]);
        // what of the bar can be read, its words with it
        let solid = |l: &Layer| {
            let shapes = l.shapes.iter().filter(|s| s.kind != Kind::Shadow);
            let shapes = shapes.map(|s| [s.x, s.y, s.w, s.h]);
            shapes
                .chain(l.glyphs.iter().map(|g| [g.x, g.y, g.w, g.h]))
                .collect::<Vec<_>>()
        };
        assert!(!bar.glyphs.is_empty());
        for b in solid(bar) {
            assert!(apart(b, place), "{b:?} under {place:?}");
        }
        for o in solid(offered) {
            assert!(o[0] >= x - 0.01 && o[0] + o[2] <= x + w + 0.01, "{o:?}");
            assert!(o[1] >= y - 0.01 && o[1] + o[3] <= y + h + 0.01, "{o:?}");
        }
        // drawn focused: the lens's glass over its own
        let lens = |s: &&Shape| s.kind == Kind::Glass && s.color == [1.0, 1.0, 1.0, 0.26];
        assert_eq!(offered.shapes.iter().filter(lens).count(), 1);
    }
}

#[test]
fn the_card_says_the_next_episode_and_when_it_starts() {
    let f = fonts();
    let said = |c: &UpNext| -> Vec<(Part, String)> {
        card_words(&f, c)
            .into_iter()
            .map(|w| (w.part, w.text))
            .collect()
    };
    let card = |starts_in| UpNext {
        item: next(),
        starts_in,
    };
    assert_eq!(
        said(&card(Some(41))),
        [
            (Part::UpNext, "Up next".to_string()),
            (Part::NextName, "S01E03 \u{b7} Part 3".to_string()),
            (Part::StartsIn, "Starts in 0:41".to_string()),
        ]
    );
    assert_eq!(said(&card(Some(0)))[2].1, "Starts now");
    assert_eq!(said(&card(Some(125)))[2].1, "Starts in 2:05");
    assert_eq!(said(&card(None)).len(), 2);
    // the longest name: two lines, the rest cut, over the countdown and inside the card
    let mut long = card(Some(3599));
    if let Some(d) = long.item.details.as_deref_mut() {
        d.title = "The Night the Lighthouse Keeper Counted Every Boat Home Again ".repeat(3);
    }
    let words = card_words(&f, &long);
    assert_eq!(words.len(), 4);
    assert!(words[2].text.ends_with('\u{2026}'));
    let [x, y, w, h] = card_place();
    for word in &words {
        assert!(word.x >= x + CARD_STILL.0 && word.x + word.w <= x + w - 24.0);
        assert!(word.y > y && word.y < y + h);
    }
    assert!(words.windows(2).all(|p| p[1].y - p[0].y >= 28.0));
    assert_eq!(skip_word(&f).text, "Skip intro");
}

#[test]
fn the_card_s_still_is_the_lists_and_a_plain_ground_stands_for_none() {
    let f = fonts();
    let mut i = next();
    assert_eq!(card_still(&i), Some(PictureId(54)));
    if let Some(a) = i.artwork.as_mut() {
        a.still = None;
    }
    assert_eq!(card_still(&i), Some(PictureId(12)), "its show's backdrop");
    i.artwork = None;
    assert_eq!(card_still(&i), None);
    let mut h = episode();
    let now = when(CREDITS + s(5));
    let v = at_rest(&mut h, now);
    let sc = scene(&h, &v, &f, now, Transfer::Sdr);
    let still = sc.shapes().find_map(|s| s.pic).expect("the still").key;
    // the one asked ahead is the one drawn
    let mut near = Vec::new();
    near_keys(&h, crate::home::Travel::None, &mut near);
    assert_eq!(near, [still]);
    // before it came, a dark ground under it
    let size = |s: &&Shape| (s.w, s.h) == CARD_STILL;
    let ground = sc.shapes().find(size).expect("its ground");
    assert_eq!(ground.kind, Kind::Fill);
    // put away: nothing asked ahead any more
    h.key(Key::Back, false, now);
    near_keys(&h, crate::home::Travel::None, &mut near);
    assert!(near.is_empty());
}

#[test]
fn over_video_the_offers_only_fade() {
    let f = fonts();
    let mut h = episode();
    let now = when(s(630));
    let mut v = at_rest(&mut h, now);
    let mut t = now;
    v.step(t);
    let mut checked = 0;
    // each comes, gives way to the overlay, comes back, goes with a seek, by itself, by a key
    let steps: [(&str, Duration, Option<Key>, Option<Offer>); 8] = [
        ("the button comes", when(INTRO.0), None, Some(Offer::Intro)),
        ("the overlay over it", when(s(662)), Some(Key::Info), None),
        ("it comes back", when(s(668)), None, Some(Offer::Intro)),
        ("it goes by itself", when(INTRO.1), None, None),
        ("the card comes", when(CREDITS), None, Some(Offer::Next)),
        (
            "the bar with it",
            when(CREDITS + s(1)),
            Some(Key::Right),
            Some(Offer::Next),
        ),
        (
            "the bar goes",
            when(CREDITS + s(5)),
            None,
            Some(Offer::Next),
        ),
        ("put away", when(CREDITS + s(6)), Some(Key::Back), None),
    ];
    for (what, at, key, want) in steps {
        // the card's countdown as it is by then: a second is no motion
        h.tick(at);
        checked += only_fades(&mut h, &mut v, &f, &mut t, at, what, |h| {
            if let Some(k) = key {
                h.key(k, false, at);
            }
            h.tick(at);
        });
        assert_eq!(offer(&h, at), want, "{what}");
    }
    assert!(checked > 60, "{checked}");
}

#[test]
fn the_card_fades_out_as_it_was_while_the_next_one_opens() {
    let f = fonts();
    let mut h = episode();
    let now = when(CREDITS + s(5));
    let mut v = at_rest(&mut h, now);
    // up for long enough that OK is its own
    let now = now + OFFER_READY;
    h.tick(now);
    v.step(now);
    let place = card_place();
    let of_card = |s: &Scene| -> Option<Layer> {
        let on = |l: &&Layer| l.shapes.iter().any(|s| (s.w, s.h) == (place[2], place[3]));
        s.layers.iter().find(on).cloned()
    };
    let was = of_card(&scene(&h, &v, &f, now, Transfer::Sdr)).expect("the card");
    h.key(Key::Select, false, now);
    let p = h.playing.as_ref().expect("the next one");
    assert_eq!(p.session, SessionId(2));
    assert_eq!(p.heading.line.as_deref(), Some("S01E03 \u{b7} Part 3"));
    assert_eq!(p.up_next(), None, "its own marks are still to come");
    v.sync(&h, now);
    v.step(now + Duration::from_millis(50));
    let sc = scene(&h, &v, &f, now, Transfer::Sdr);
    let going = of_card(&sc).expect("still going");
    assert!(going.alpha < 1.0 && going.alpha > 0.0, "{}", going.alpha);
    assert_eq!((&going.shapes, &going.glyphs), (&was.shapes, &was.glyphs));
    v.step(now + s(3));
    let sc = scene(&h, &v, &f, now, Transfer::Sdr);
    assert!(of_card(&sc).is_none(), "gone");
    // stopped instead: nothing of it over Home
    let mut h = episode();
    let mut v = at_rest(&mut h, now);
    h.key(Key::Stop, false, now);
    v.sync(&h, now);
    assert!(v.play.card.is_none() && v.play.up_next.value == 0.0);
}
