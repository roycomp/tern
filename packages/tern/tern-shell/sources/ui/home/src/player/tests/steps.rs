// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Skipping by steps: what the presses come to, when the skip is asked and when it is dropped,
//! the film's ends, and the settings.

use tern_api::settings::fake::FakeSettings;
use tern_api::settings::{ListItem, SettingKey, SettingsId, SettingsRequest, Snapshot, Value};

use super::super::steps::{COUNTS_FOR, DELAY_KEY, STEPS_KEY};
use super::*;

const DELAY: Duration = Duration::from_millis(750);

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

const fn s(n: u64) -> Duration {
    Duration::from_secs(n)
}

impl Rig {
    /// The steps on (all others off) and the delay, set in the core and followed.
    fn steps(&mut self, on: &[i32], delay: i64) {
        let items = tern_api::settings::SKIP_STEPS.iter().map(|i| ListItem {
            item: i.to_string(),
            on: on.iter().any(|s| s.to_string() == *i),
        });
        let values = [
            (STEPS_KEY, Value::List(items.collect())),
            (DELAY_KEY, Value::Number(delay)),
        ];
        for (key, value) in values {
            self.core.send(Request::Settings(SettingsRequest::Set {
                id: SettingsId(1),
                key: SettingKey::new(key),
                value,
            }));
            self.core.take_ready();
        }
        self.p.steps = Steps::of(&self.core.settings());
    }

    /// The film playing for `at`, nothing over it.
    fn playing_at(name: &str, at: Duration) -> Rig {
        let mut r = Rig::playing(name);
        let from = r.position().unwrap_or_default();
        r.wait(at.checked_sub(from).expect("ahead"));
        r.wait(Duration::ZERO);
        assert_eq!(r.position(), Some(at));
        assert_eq!(r.p.next_deadline(r.now), None, "at rest");
        r
    }

    fn core_at(&self) -> Duration {
        self.core.progress().map(|p| p.position).expect("playing")
    }
}

#[test]
fn the_presses_come_to_one_skip_asked_once_after_the_last() {
    let mut r = Rig::playing_at(FILM, s(100));
    let mut from = s(100);
    for n in 1..=3 {
        r.key(Key::Right);
        assert!(r.p.bar_visible(r.now) && !r.p.overlay_visible(r.now));
        assert_eq!(r.position(), Some(from + s(10 * n)), "where it will land");
        assert!(r.seeks().is_empty());
        if n < 3 {
            r.wait(ms(700));
            from += ms(700);
        }
    }
    // the loop sleeps until it is due: nothing else wakes it for the skip
    r.wait(DELAY - ms(1));
    assert!(r.seeks().is_empty());
    assert_eq!(r.p.next_deadline(r.now), Some(r.now + ms(1)));
    r.wait(ms(1));
    assert_eq!(r.seeks(), [30_000], "the whole, once");
    from += DELAY;
    assert_eq!(r.position(), Some(from + s(30)));
    assert_eq!(r.core_at(), from + s(30));
    r.sleep(s(20));
    assert_eq!(r.seeks(), [30_000]);
    assert!(!r.p.shows(r.now));
    // the next press begins again
    r.key(Key::Left);
    r.wait(DELAY);
    assert_eq!(r.seeks(), [30_000, -10_000]);
}

#[test]
fn the_steps_on_are_gone_through_then_the_longest_once_more_each_time() {
    let mut r = Rig::playing_at(FILM, s(1000));
    r.steps(&[-600, -30, 10, 30, 60], 750);
    r.key(Key::Pause);
    r.key(Key::Back);
    r.wait(s(1));
    let from = r.position().expect("a position");
    for total in [10, 30, 60, 120, 180] {
        r.key(Key::FastForward);
        assert_eq!(r.position(), Some(from + s(total)));
    }
    r.wait(DELAY);
    assert_eq!(r.seeks(), [180_000], "the total, no sum of the steps");
    r.wait(s(1));
    let from = r.position().expect("a position");
    for total in [30, 600] {
        r.key(Key::Rewind);
        assert_eq!(r.position(), Some(from - s(total)));
    }
    r.wait(DELAY);
    assert_eq!(r.seeks(), [180_000, -600_000]);
}

#[test]
fn a_press_the_other_way_takes_one_off_and_none_left_asks_nothing() {
    let mut r = Rig::playing_at(FILM, s(1000));
    r.steps(&[-10, 10, 30, 60], 750);
    for (key, by) in [
        (Key::Right, 10),
        (Key::Right, 30),
        (Key::Right, 60),
        (Key::Left, 30),
        (Key::Left, 10),
        (Key::Left, 0),
    ] {
        r.key(key);
        assert_eq!(r.position(), Some(s(1000 + by)), "{key:?}");
        assert!(r.p.bar_visible(r.now));
    }
    // back where it began: nothing to ask, and the bar goes its while after
    r.sleep(BAR_FOR + ms(1));
    assert!(r.seeks().is_empty());
    assert!(!r.p.shows(r.now));
    // on past none, the other way's steps
    for key in [Key::Right, Key::Left, Key::Left, Key::Left] {
        r.key(key);
    }
    r.wait(DELAY);
    assert_eq!(r.seeks(), [-20_000]);
}

#[test]
fn the_ui_wakes_by_itself_for_the_skip_playing_or_paused() {
    for paused in [false, true] {
        for delay in [250, 750, 3000] {
            let mut r = Rig::playing_at(FILM, s(1000));
            r.steps(&[-10, 10], delay);
            if paused {
                r.key(Key::Pause);
                r.key(Key::Back);
                assert!(!r.p.shows(r.now) && !r.ended);
                r.sleep(s(5));
                assert_eq!(r.p.next_deadline(r.now), None);
            }
            r.key(Key::Right);
            let due = r.now + ms(delay as u64);
            // woken only by its own deadlines, the bar up all the while
            while r.seeks().is_empty() {
                assert!(r.p.bar_visible(r.now) || r.now == due);
                let at = r.p.next_deadline(r.now).expect("something is due");
                r.wait(at - r.now);
                assert!(r.now <= due, "late");
            }
            assert_eq!(r.now, due);
            assert_eq!(r.seeks(), [10_000]);
            // and the bar stays its while once it is asked
            r.sleep(BAR_FOR - ms(1));
            assert!(r.p.bar_visible(r.now), "{paused} {delay}");
            r.sleep(s(1));
            assert!(!r.p.shows(r.now));
        }
    }
}

#[test]
fn without_a_delay_each_press_asks_what_it_adds_and_counts_on_for_a_second() {
    let mut r = Rig::playing_at(FILM, s(1000));
    r.steps(&[-10, 10, 30, 60], 0);
    for _ in 0..4 {
        r.key(Key::Right);
        r.wait(COUNTS_FOR);
    }
    r.key(Key::Left);
    assert_eq!(r.seeks(), [10_000, 20_000, 30_000, 60_000, -60_000]);
    // later than a second: from the first step again
    r.wait(COUNTS_FOR + ms(1));
    r.key(Key::Right);
    r.key(Key::Left);
    r.key(Key::Left);
    assert_eq!(r.seeks()[5..], [10_000, -10_000, -10_000]);
    r.sleep(s(30));
    assert_eq!(r.seeks().len(), 8, "nothing left over");
}

#[test]
fn a_direction_without_a_step_on_does_nothing() {
    let mut r = Rig::playing_at(FILM, s(1000));
    r.steps(&[-30], 750);
    for key in [Key::Right, Key::FastForward] {
        r.key(key);
        r.held(key);
        assert!(!r.p.shows(r.now), "{key:?}: no bar");
    }
    // nor to a skip that waits, which goes at its time
    r.key(Key::Left);
    r.wait(ms(500));
    r.key(Key::Right);
    r.wait(ms(250));
    assert_eq!(r.seeks(), [-30_000]);
    r.steps(&[], 0);
    r.wait(s(30));
    for key in [Key::Right, Key::FastForward, Key::Left, Key::Rewind] {
        r.key(key);
    }
    assert!(!r.p.shows(r.now));
    assert_eq!(r.seeks().len(), 1);
}

#[test]
fn a_held_key_counts_every_so_often_and_the_skip_waits_for_its_release() {
    let mut r = Rig::playing_at(FILM, s(1000));
    r.steps(&[-10, 10], 250);
    r.key(Key::Right);
    // 3 s held, a repeat each 100 ms: one more press each 300
    for _ in 0..30 {
        r.wait(ms(100));
        r.held(Key::Right);
    }
    assert!(r.seeks().is_empty(), "held on: still waiting");
    assert_eq!(r.position(), Some(s(1000 + 3 + 110)));
    r.wait(ms(250));
    assert_eq!(r.seeks(), [110_000]);
}

#[test]
fn another_skip_asks_the_waiting_one_first() {
    let chapter = |step| PlaybackRequest::Chapter { session: S1, step };
    let by = |millis| PlaybackRequest::SeekBy {
        session: S1,
        millis,
    };
    for (key, then, at) in [
        (Key::SkipForward, by(60_000), s(1080)),
        (Key::SkipBackward, by(-60_000), s(960)),
        (Key::Up, chapter(ChapterStep::Next), s(1200)),
        (Key::Down, chapter(ChapterStep::Previous), s(600)),
    ] {
        let mut r = Rig::playing_at(FILM, s(1000));
        r.key(Key::Right);
        r.key(Key::Right);
        r.asked.clear();
        r.key(key);
        assert_eq!(r.asked, [by(20_000), then], "{key:?}");
        assert_eq!(r.position(), Some(at), "{key:?}");
        assert_eq!(r.core_at(), at, "{key:?}");
        r.sleep(s(20));
        assert_eq!(r.seeks().iter().filter(|m| **m == 20_000).count(), 1);
        // the next press counts from there
        r.key(Key::Right);
        r.wait(DELAY);
        assert_eq!(r.seeks().last(), Some(&10_000));
    }
}

#[test]
fn a_pause_a_list_or_a_track_doesnt_lose_the_waiting_skip() {
    for key in [Key::Select, Key::PlayPause, Key::Pause, Key::Play] {
        let mut r = Rig::playing_at(FILM, s(1000));
        r.key(Key::Right);
        r.wait(ms(100));
        r.key(key);
        assert!(r.seeks().is_empty());
        let there = r.position();
        assert_eq!(there, Some(s(1010) + ms(100)), "the overlay's bar says it");
        r.sleep(ms(650));
        assert_eq!(r.seeks(), [10_000], "{key:?}");
        // paused, resumed: made too
        r.key(Key::FastForward);
        r.key(Key::PlayPause);
        r.sleep(DELAY);
        assert_eq!(r.seeks(), [10_000, 10_000], "{key:?}");
    }
    // the audio's list opened and one picked, a skip waiting from before or from within
    for within in [false, true] {
        let mut r = Rig::playing_at(TRACKS, s(1000));
        if !within {
            r.key(Key::Right);
        }
        r.key(Key::Select);
        r.key(Key::Left);
        r.key(Key::Select);
        assert_eq!(r.p.popup.map(|p| p.kind), Some(ListKind::Audio));
        if within {
            r.key(Key::FastForward);
        }
        r.key(Key::Down);
        r.key(Key::Select);
        assert!(matches!(
            r.last(),
            Some(PlaybackRequest::SelectAudio { .. })
        ));
        assert!(r.seeks().is_empty());
        r.sleep(DELAY);
        assert_eq!(r.seeks(), [10_000], "{within}");
    }
}

#[test]
fn the_end_of_the_session_drops_the_waiting_skip() {
    for key in [Key::Stop, Key::Back] {
        let mut r = Rig::playing_at(FILM, s(1000));
        r.key(Key::Right);
        r.key(key);
        assert!(r.ended, "{key:?}");
        assert_eq!(r.last(), Some(&PlaybackRequest::Stop { session: S1 }));
        r.wait(s(5));
        assert!(r.seeks().is_empty(), "{key:?}");
    }
    let mut r = Rig::playing_at(FILM, s(1000));
    r.key(Key::Right);
    let e = r.core.finished();
    r.deliver(e);
    assert!(r.ended);
    r.wait(s(5));
    assert!(r.seeks().is_empty());
}

#[test]
fn skip_intro_goes_to_its_end_whatever_waits() {
    let mut r = Rig::playing_at(TRACKS, s(100));
    r.steps(&[-10, 10], 3000);
    r.p.set_marks(Box::new(tern_api::library::Marks {
        intro: Some((s(95), s(150))),
        credits: None,
        next: None,
    }));
    r.wait(s(1));
    r.wait(s(1));
    r.key(Key::Right);
    r.wait(ms(500));
    assert_eq!(r.p.offer(r.now), Some(Offer::Intro));
    r.key(Key::Select);
    assert_eq!(r.position(), Some(s(150)));
    assert_eq!(r.core_at(), s(150));
    r.sleep(s(10));
    assert_eq!(r.seeks(), [47_500], "one seek");
}

#[test]
fn a_skip_stays_in_the_film_at_both_ends() {
    // the start: the bar at 0:00 however far back, and as many on again undo it
    let mut r = Rig::playing_at(FILM, s(15));
    for at in [5, 0, 0] {
        r.key(Key::Left);
        assert_eq!(r.position(), Some(s(at)));
    }
    r.key(Key::Right);
    r.key(Key::Right);
    assert_eq!(r.position(), Some(s(5)));
    r.key(Key::Left);
    r.wait(DELAY);
    assert_eq!(r.seeks(), [-20_000]);
    assert_eq!((r.position(), r.core_at()), (Some(s(0)), s(0)));
    // the end
    let mut r = Rig::playing(FILM);
    r.wait(s(1));
    let end = r.p.duration().expect("the film's length");
    let mut r = Rig::playing_at(FILM, end - s(15));
    r.key(Key::Pause);
    for at in [end - s(5), end, end] {
        r.key(Key::FastForward);
        assert_eq!(r.position(), Some(at));
    }
    r.wait(DELAY);
    assert_eq!(r.seeks(), [30_000]);
    assert_eq!((r.position(), r.core_at()), (Some(end), end));
}

#[test]
fn a_refused_skip_is_taken_back() {
    let mut r = Rig::playing_at(FILM, s(1000));
    r.key(Key::Pause);
    r.key(Key::Right);
    r.key(Key::FastForward);
    r.wait(DELAY);
    let mut p = r.p.clone();
    p.key(Key::FastForward, false, r.now);
    let due = r.now + DELAY;
    let (_, asks) = p.tick(due);
    let before = r.position().expect("a position");
    assert_eq!(p.position(due), Some(before + s(10)));
    let request = asks.into_iter().next().expect("the seek");
    let refusal = Refusal::Busy;
    let out = p.on_event(PlaybackEvent::Refused { request, refusal }, due);
    assert_eq!(out, Out::default());
    assert_eq!(p.position(due), Some(before));
}

#[test]
fn the_settings_give_the_steps_and_what_is_missing_its_default() {
    let bare = |settings| Snapshot {
        settings,
        groups: Vec::new(),
        detection: tern_api::settings::Detection::Nothing,
        ui_mode: None,
        ui_mode_outcome: None,
    };
    let first = Steps::default();
    assert_eq!(Steps::of(&bare(Vec::new())), first);
    let core = FakeSettings::new().snapshot();
    assert_eq!(Steps::of(&core), first, "the core's own defaults");
    // held as something else
    let mut all = core.settings.clone();
    for x in &mut all {
        x.value = Value::Switch(true);
    }
    assert_eq!(Steps::of(&bare(all)), first);
}
