// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! After the box slept (`tern_api::power`, "Sleep"): the link's clock stood still, the wall
//! clock went on, and the core says `PlaneEvent::Redraw`. The first frame has the time and the
//! day right wherever they show, and what moved or ran when it slept goes on to its end.

use tern_api::library::Date;

use super::wizard::settings_on;
use super::*;
use crate::clock::{Clock, Day};
use crate::home::{Focus, HeroButton, Tab, Toast};
use crate::layout::SAID;
use crate::testing::{episode, stock, waiting};

/// The clock at `h`:`m` on a day, in UTC.
fn clock(year: u16, month: u8, day: u8, h: u32, m: u32) -> Clock {
    let d = Day::of(Date { year, month, day }).0 * 86_400;
    let d = u32::try_from(d).expect("a day after 1970");
    Clock::fixed(Some(d + h * 3600 + m * 60))
}

/// The box slept until `clock` says: nothing ran, then the core's word.
fn wakes(r: &mut Rig, clock: Clock) {
    r.front.clock = clock;
    r.next(Next::Plane(PlaneEvent::Redraw));
}

/// Every text laid out in the next refresh.
fn said_in_a_frame(r: &mut Rig) -> Vec<String> {
    SAID.with(|s| s.borrow_mut().clear());
    r.frame();
    SAID.with(|s| std::mem::take(&mut *s.borrow_mut()))
}

fn has(said: &[String], text: &str) -> bool {
    said.iter().any(|s| s == text)
}

/// The scene last drawn.
fn last(r: &Rig) -> Scene {
    r.log.borrow().last.clone().expect("a frame")
}

#[test]
fn the_first_frame_after_a_wake_has_the_time_and_the_day_right() {
    let mut r = Rig::new();
    // Friday 1 January 2027, 22:00; on TV a series that waits for Monday's episode
    r.front.clock = clock(2027, 1, 1, 22, 0);
    r.rest();
    let monday = Date {
        year: 2027,
        month: 1,
        day: 4,
    };
    let h = &mut r.front.home;
    h.tab = Tab::Tv;
    stock(
        h,
        Kind::Shows,
        vec![waiting(502, 7, monday, None)],
        vec![episode(502, 7, 2)],
        None,
    );
    h.focus = Focus::Hero(HeroButton::Details);
    r.next(Next::Plane(PlaneEvent::Redraw));
    let before = said_in_a_frame(&mut r);
    assert!(has(&before, "22:00"), "{before:?}");
    assert!(has(&before, "Next episode Monday"), "{before:?}");
    r.rest();
    let drawn = r.frames();
    // it sleeps until Monday, 07:05
    wakes(&mut r, clock(2027, 1, 4, 7, 5));
    let after = said_in_a_frame(&mut r);
    assert_eq!(r.frames(), drawn + 1, "drawn at once");
    assert!(has(&after, "07:05") && !has(&after, "22:00"), "{after:?}");
    assert!(has(&after, "Next episode today"), "{after:?}");
    assert!(!has(&after, "Next episode Monday"), "{after:?}");
    // whole: nothing is left for a later frame to put right
    let first = last(&r);
    for _ in 0..30 {
        r.frame();
    }
    assert_eq!(r.frames(), drawn + 1);
    // a wake within the minute: nothing differs, and the frame goes out all the same
    r.next(Next::Plane(PlaneEvent::Redraw));
    r.frame();
    assert_eq!(r.frames(), drawn + 2);
    assert!(last(&r) == first);
}

#[test]
fn the_backups_days_are_told_by_the_new_day_in_the_first_frame() {
    use tern_api::backup::BackupAt;
    use tern_api::fake::FAKE_BACKUP;
    let mut r = Rig::new();
    // later in the year of the fake's backup, then the year after
    let of = |at: BackupAt| {
        let t = i64::try_from(at.0).expect("a time");
        crate::clock::Today::at(t, std::sync::Arc::default())
            .day
            .date()
    };
    let made = of(FAKE_BACKUP);
    r.front.clock = clock(made.year, 12, 31, 23, 0);
    settings_on(&mut r, crate::backup::PLACE.0);
    r.rest();
    let year = made.year.to_string();
    r.next(Next::Plane(PlaneEvent::Redraw));
    let named = |said: &[String]| said.iter().any(|s| s.contains(&year));
    let before = said_in_a_frame(&mut r);
    assert!(!named(&before), "{before:?}");
    r.rest();
    let drawn = r.frames();
    wakes(&mut r, clock(made.year + 1, 1, 1, 9, 0));
    let after = said_in_a_frame(&mut r);
    assert!(named(&after), "{after:?}");
    for _ in 0..30 {
        r.frame();
    }
    assert_eq!(r.frames(), drawn + 1, "right the first time");
}

/// A move under way, a key held and a message showing as the box sleeps, a frame on its way
/// to the screen: all end as they do without a sleep.
#[test]
fn what_moved_when_the_box_slept_goes_on_to_its_end() {
    let run = |sleeps: bool| {
        let mut r = Rig::new();
        r.front.home.set_seed(1);
        r.front.clock = clock(2027, 1, 1, 22, 0);
        r.rest();
        r.key(Key::Down);
        r.key(Key::Down);
        r.rest();
        r.front.home.toast = Some(Toast {
            text: "A message".to_string(),
            until: r.now() + Duration::from_secs(2),
        });
        r.key(Key::Right);
        for _ in 0..4 {
            r.frame();
        }
        r.next(Next::Event(CoreEvent::Input(InputEvent::Key(KeyEvent {
            key: Key::Right,
            state: KeyState::Repeated,
        }))));
        // drawn and given to the display, not yet on screen
        r.turn();
        assert!(r.front.in_flight().is_some() && r.front.busy(), "it moves");
        let focus = r.front.home.focus;
        if sleeps {
            // the key let go in the sleep: its release never comes
            wakes(&mut r, clock(2027, 1, 1, 22, 0));
        }
        let drawn = r.frames();
        r.frame();
        r.frame();
        assert!(r.frames() > drawn, "it goes on");
        // well before the message is over
        for _ in 0..60 {
            r.frame();
        }
        assert!(r.front.home.toast.is_some());
        for _ in 0..180 {
            r.frame();
        }
        assert!(r.front.home.toast.is_none(), "over at its time");
        r.rest();
        assert_eq!(r.front.home.focus, focus, "no key repeats by itself");
        assert!(!r.front.busy() && r.front.in_flight().is_none());
        (last(&r), focus)
    };
    let (slept, stayed) = (run(true), run(false));
    assert_eq!(slept.1, stayed.1);
    assert!(slept.0 == stayed.0, "the same picture at the end");
}
