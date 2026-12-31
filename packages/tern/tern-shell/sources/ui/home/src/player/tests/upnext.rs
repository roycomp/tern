// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Up next and Skip intro: when each shows, what its keys do, and how seldom the progress is
//! asked for them. The marks are given by hand (the rig plays files by their path).

use tern_api::library::Marks;
use tern_api::playback::fake::DEFAULT_DURATION;

use super::super::upnext::{LOOK_BEFORE, LOOK_EVERY, OFFER_READY, SKIP_LEAST};
use super::*;

const fn s(n: u64) -> Duration {
    Duration::from_secs(n)
}

const INTRO: (Duration, Duration) = (s(95), s(150));
/// 90 s before the end.
const CREDITS: Duration = s(2 * 3600 + 11 * 60 + 7 - 90);

fn next() -> LibItem {
    crate::testing::episode(12, 7, 3)
}

fn marks() -> Marks {
    Marks {
        intro: Some(INTRO),
        credits: Some(CREDITS),
        next: Some(next()),
    }
}

/// An episode playing with these marks, nothing over it.
fn episode(marks: Marks) -> Rig {
    let mut r = Rig::playing(TRACKS);
    r.p.set_marks(Box::new(marks));
    r.wait(Duration::ZERO);
    r
}

impl Rig {
    fn offer(&self) -> Option<Offer> {
        self.p.offer(self.now)
    }

    /// On to `at` in the file, playing.
    fn play_to(&mut self, at: Duration) {
        let from = self.position().expect("the position");
        self.wait(at.checked_sub(from).expect("ahead"));
        // as the loop would: at what is due now
        while self
            .p
            .next_deadline(self.now)
            .is_some_and(|t| t <= self.now)
        {
            self.wait(Duration::ZERO);
        }
        assert_eq!(self.position(), Some(at));
    }

    /// A seek of the person's that lands, `at` in the file, its bar gone.
    fn seek_to(&mut self, at: Duration) {
        let from = self.position().expect("the position");
        let to = i64::try_from(at.as_millis()).expect("fits");
        let by = to - i64::try_from(from.as_millis()).expect("fits");
        let out = self.p.skip(Skip::By(by), false, self.now);
        self.take(out);
        self.wait(SETTLE);
        self.wait(BAR_FOR);
        assert!(!self.p.bar_visible(self.now));
    }

    fn progresses(&self) -> usize {
        let is = |q: &&PlaybackRequest| matches!(q, PlaybackRequest::Progress { .. });
        self.asked.iter().filter(is).count()
    }

    /// The loop itself for `dt`: asleep until each deadline; how many times it woke.
    pub(super) fn sleep(&mut self, dt: Duration) -> usize {
        let end = self.now + dt;
        let mut woken = 0;
        loop {
            let at = self.p.next_deadline(self.now).map_or(end, |t| t.min(end));
            self.wait(at.saturating_sub(self.now));
            if self.now >= end {
                return woken;
            }
            woken += 1;
            assert!(woken < 10_000, "it turns");
        }
    }
}

#[test]
fn skip_intro_shows_in_the_intro_and_goes_by_itself() {
    let mut r = episode(marks());
    r.play_to(INTRO.0 - Duration::from_millis(1));
    assert_eq!(r.offer(), None);
    assert!(!r.p.shows(r.now));
    r.play_to(INTRO.0);
    assert_eq!(r.offer(), Some(Offer::Intro));
    assert!(r.p.shows(r.now));
    // not worth it with under 3 s left
    r.play_to(INTRO.1 - SKIP_LEAST);
    assert_eq!(r.offer(), Some(Offer::Intro));
    r.play_to(INTRO.1 - SKIP_LEAST + Duration::from_millis(1));
    assert_eq!(r.offer(), None);
    // left alone it asked nothing of the core but the progress
    assert!(r.seeks().is_empty());
    // no intro known: no button
    let mut r = episode(Marks {
        intro: None,
        ..marks()
    });
    r.play_to(s(100));
    assert_eq!(r.offer(), None);
}

#[test]
fn ok_on_skip_intro_seeks_to_its_end_and_the_button_goes() {
    let mut r = episode(marks());
    r.play_to(s(99));
    r.wait(OFFER_READY);
    r.key(Key::Select);
    assert_eq!(r.seeks(), [50_000]);
    assert_eq!(r.offer(), None, "gone at once");
    assert!(!r.p.overlay_visible(r.now) && !r.p.bar_visible(r.now));
    assert_eq!(r.p.phase, PlayState::Playing, "OK didn't pause");
    r.wait(SETTLE);
    assert!(r.position() >= Some(INTRO.1));
    // OK is Play/Pause's again
    r.key(Key::Select);
    assert_eq!(r.p.phase, PlayState::Paused);
    assert_eq!(r.seeks(), [50_000]);
}

/// As the card's: an OK as the button comes up pauses the video.
#[test]
fn ok_is_skip_intros_only_once_it_has_been_up_for_a_second() {
    let ms = Duration::from_millis;
    for after in [ms(0), ms(500), OFFER_READY - ms(1), OFFER_READY] {
        let mut r = episode(marks());
        r.play_to(INTRO.0);
        assert_eq!(r.offer(), Some(Offer::Intro));
        // the loop needn't have turned since it came up
        r.now += after;
        let out = r.p.key(Key::Select, false, r.now);
        if after < OFFER_READY {
            let pause = PlaybackRequest::Pause { session: S1 };
            assert_eq!(out.requests, [pause], "{after:?}");
        } else {
            let seek = matches!(out.requests[..], [PlaybackRequest::SeekBy { .. }]);
            assert!(seek, "{after:?}: {:?}", out.requests);
        }
    }
}

#[test]
fn a_seek_that_lands_short_doesnt_bring_the_button_back_but_the_persons_own_does() {
    let mut r = episode(marks());
    r.play_to(s(99));
    r.wait(OFFER_READY);
    let out = r.p.key(Key::Select, false, r.now);
    assert_eq!(out.requests.len(), 1);
    // it lands 8 s before the end: the picture there is a key frame
    let short = Progress {
        position: INTRO.1 - s(8),
        ..*r.p.progress().expect("asked before")
    };
    let at = |now| Progress {
        at: Monotonic::from_duration(now),
        ..short
    };
    r.p.on_event(PlaybackEvent::Seeked { session: S1 }, r.now);
    r.now += SETTLE;
    let progress = PlaybackEvent::Progress {
        session: S1,
        progress: at(r.now),
    };
    r.p.on_event(progress, r.now);
    assert_eq!(r.position(), Some(INTRO.1 - s(8)));
    assert_eq!(r.offer(), None);
    // the person goes back into it: offered again, through the bar and after it
    let out = r.p.key(Key::Left, false, r.now);
    assert_eq!(out, Out::default(), "it waits for another press");
    assert_eq!(r.offer(), Some(Offer::Intro));
    assert!(r.p.bar_visible(r.now));
    // and so once the core refused the button's seek
    let mut r = episode(marks());
    r.play_to(s(99));
    r.wait(OFFER_READY);
    let out = r.p.key(Key::Select, false, r.now);
    assert_eq!(r.offer(), None);
    let request = out.requests.into_iter().next().expect("the seek");
    let refused = PlaybackEvent::Refused {
        request,
        refusal: Refusal::Busy,
    };
    r.p.on_event(refused, r.now);
    r.wait(Duration::ZERO);
    assert_eq!(r.offer(), Some(Offer::Intro));
}

#[test]
fn back_puts_skip_intro_away_for_the_session_and_doesnt_stop_the_file() {
    let mut r = episode(marks());
    r.play_to(s(100));
    r.key(Key::Back);
    assert!(!r.ended);
    assert_eq!(r.offer(), None);
    r.seek_to(s(90));
    r.play_to(s(100));
    assert_eq!(r.offer(), None, "put away");
    // the card is another matter
    r.seek_to(CREDITS);
    assert_eq!(r.offer(), Some(Offer::Next));
    r.seek_to(s(300));
    r.key(Key::Back);
    assert!(r.ended, "Back stops again");
}

#[test]
fn the_card_shows_from_the_credits_on_and_ok_plays_the_next_at_once() {
    let mut r = episode(marks());
    r.seek_to(CREDITS - s(10));
    assert_eq!(r.offer(), None);
    r.play_to(CREDITS);
    assert_eq!(r.offer(), Some(Offer::Next));
    r.play_to(CREDITS + s(60));
    assert_eq!(r.offer(), Some(Offer::Next), "until the end");
    let out = r.p.key(Key::Select, false, r.now);
    assert_eq!(out.next.as_deref(), Some(&next()));
    assert!(out.requests.is_empty() && !out.ended);
    // a held OK is the press that brought it here: nothing
    let out = r.p.key(Key::Select, true, r.now);
    assert_eq!(out, Out::default());
    // none without a next one, nor a button's worth of keys
    let mut r = episode(Marks {
        next: None,
        ..marks()
    });
    r.seek_to(CREDITS + s(5));
    assert_eq!(r.offer(), None);
}

/// An OK meant for the video as the card comes up pauses it: OK is the card's only once it has
/// been up for a second, each time it comes up.
#[test]
fn ok_is_the_cards_only_once_it_has_been_up_for_a_second() {
    let ms = Duration::from_millis;
    let at = |after: Duration| {
        let mut r = episode(marks());
        r.seek_to(CREDITS - s(10));
        r.play_to(CREDITS);
        assert_eq!(r.offer(), Some(Offer::Next));
        // the loop needn't have turned since the card came up
        r.now += after;
        r
    };
    for after in [ms(0), ms(1), OFFER_READY - ms(1)] {
        let mut r = at(after);
        assert_eq!(r.offer(), Some(Offer::Next), "{after:?}: the card is up");
        let out = r.p.key(Key::Select, false, r.now);
        assert_eq!(out.next, None, "{after:?}");
        let pause = PlaybackRequest::Pause { session: S1 };
        assert_eq!(out.requests, [pause], "{after:?}");
        assert!(r.p.overlay_visible(r.now), "{after:?}");
    }
    let mut r = at(OFFER_READY);
    let out = r.p.key(Key::Select, false, r.now);
    assert_eq!(out.next.as_deref(), Some(&next()));
    assert!(out.requests.is_empty());
    // Back puts it away from the first instant, and the file plays on
    let mut r = at(ms(0));
    r.key(Key::Back);
    assert!(!r.ended);
    assert_eq!(r.offer(), None);

    // paused by it and played again: the card comes back once the overlay is gone, and its
    // second starts again
    let mut r = at(ms(0));
    r.key(Key::Select);
    assert_eq!(r.p.phase, PlayState::Paused);
    r.wait(s(20));
    r.key(Key::Select);
    assert_eq!(r.p.phase, PlayState::Playing);
    r.wait(OVERLAY_FOR);
    assert_eq!(r.offer(), Some(Offer::Next));
    let out = r.p.key(Key::Select, false, r.now + OFFER_READY - ms(1));
    assert_eq!(out.next, None);
    r.p.close_overlay();
    r.wait(ms(0));
    r.wait(OFFER_READY);
    let out = r.p.key(Key::Select, false, r.now);
    assert_eq!(out.next.as_deref(), Some(&next()));
}

#[test]
fn seeking_past_the_credits_shows_the_card_and_back_before_them_hides_it() {
    let mut r = episode(marks());
    r.seek_to(CREDITS - s(5));
    r.key(Key::Right);
    assert_eq!(r.offer(), Some(Offer::Next), "at once, with the bar up");
    assert!(r.p.bar_visible(r.now));
    r.key(Key::Left);
    r.key(Key::Left);
    assert_eq!(r.offer(), None);
    r.wait(SETTLE);
    r.wait(BAR_FOR);
    r.play_to(CREDITS);
    assert_eq!(r.offer(), Some(Offer::Next), "reached again");
    // put away: not again, however it is reached
    r.key(Key::Back);
    assert!(!r.ended);
    assert_eq!(r.offer(), None);
    r.seek_to(CREDITS - s(5));
    r.play_to(CREDITS + s(1));
    assert_eq!(r.offer(), None);
}

#[test]
fn the_file_s_end_plays_the_next_unless_put_away_and_other_ends_dont() {
    let ends = |r: &mut Rig, end: End| {
        let e = PlaybackEvent::Ended { session: S1, end };
        r.p.on_event(e, r.now)
    };
    // the card never seen (its time not known, or passed under the overlay)
    for credits in [Some(CREDITS), None] {
        let mut r = episode(Marks { credits, ..marks() });
        let out = ends(&mut r, End::Finished);
        assert_eq!(out.next.as_deref(), Some(&next()));
        assert!(!out.ended && out.toast.is_none());
    }
    // put away: as without it
    let mut r = episode(marks());
    r.seek_to(CREDITS + s(1));
    r.key(Key::Back);
    let out = ends(&mut r, End::Finished);
    assert!(out.ended && out.next.is_none());
    // the last episode, a film: as ever
    let mut r = episode(Marks {
        next: None,
        ..marks()
    });
    let out = ends(&mut r, End::Finished);
    assert!(out.ended && out.next.is_none());
    // any other end
    let failure = Failure {
        kind: FailureKind::Unreadable,
        errno: None,
    };
    for end in [
        End::Stopped,
        End::Replaced,
        End::TvStandby,
        End::SourceLost,
        End::ModeGone,
        End::Failed(failure),
    ] {
        let mut r = episode(marks());
        r.seek_to(CREDITS + s(1));
        let out = ends(&mut r, end);
        assert!(out.ended && out.next.is_none(), "{end:?}");
        assert_eq!(out.toast, words::end_message(TRACKS, end));
    }
}

#[test]
fn every_key_but_ok_and_back_keeps_its_meaning_under_an_offer() {
    for at in [s(100), CREDITS + s(5)] {
        let on = || {
            let mut r = episode(marks());
            r.seek_to(at);
            assert!(r.offer().is_some());
            r.asked.clear();
            r
        };
        for (key, by) in [
            (Key::Left, -10_000),
            (Key::Right, 10_000),
            (Key::Rewind, -10_000),
            (Key::FastForward, 10_000),
            (Key::SkipBackward, -60_000),
            (Key::SkipForward, 60_000),
        ] {
            let mut r = on();
            r.key(key);
            assert!(r.p.bar_visible(r.now));
            r.sleep(Duration::from_millis(750));
            assert_eq!(r.seeks(), [by], "{key:?}");
        }
        for (key, step) in [
            (Key::Up, ChapterStep::Next),
            (Key::Down, ChapterStep::Previous),
        ] {
            let mut r = on();
            r.key(key);
            let want = PlaybackRequest::Chapter { session: S1, step };
            assert!(r.asked.contains(&want), "{key:?}");
        }
        for (key, want) in [
            (
                Key::Subtitle,
                PlaybackRequest::CycleSubtitles { session: S1 },
            ),
            (Key::Yellow, PlaybackRequest::CycleSubtitles { session: S1 }),
            (Key::Audio, PlaybackRequest::CycleAudio { session: S1 }),
            (Key::Green, PlaybackRequest::CycleAudio { session: S1 }),
            (Key::PlayPause, PlaybackRequest::Pause { session: S1 }),
            (Key::Pause, PlaybackRequest::Pause { session: S1 }),
        ] {
            let mut r = on();
            r.key(key);
            assert!(r.asked.contains(&want), "{key:?}");
            assert!(r.p.overlay_visible(r.now));
            assert_eq!(r.offer(), None, "{key:?}: the overlay has the screen");
        }
        let mut r = on();
        r.key(Key::Stop);
        assert!(r.ended);
        assert!(r.asked.contains(&PlaybackRequest::Stop { session: S1 }));
    }
}

#[test]
fn an_offer_waits_under_the_overlay_a_list_the_facts_and_a_pause() {
    let mut r = episode(marks());
    r.seek_to(CREDITS + s(2));
    assert_eq!(r.offer(), Some(Offer::Next));
    // the overlay while playing: OK is its control's
    r.key(Key::Info);
    assert_eq!(r.offer(), None);
    r.key(Key::Select);
    assert_eq!(r.p.phase, PlayState::Paused, "OK paused");
    assert_eq!(r.offer(), None);
    // the audio's list, then the facts
    r.key(Key::Left);
    r.key(Key::Select);
    assert!(r.p.popup.is_some());
    assert_eq!(r.offer(), None);
    r.key(Key::Back);
    for _ in 0..3 {
        r.key(Key::Right);
    }
    r.key(Key::Select);
    assert!(r.p.info_visible(r.now));
    assert_eq!(r.offer(), None);
    // paused with nothing up: none still, and OK plays
    r.key(Key::Back);
    r.key(Key::Back);
    assert!(!r.p.overlay_visible(r.now));
    assert_eq!(r.p.phase, PlayState::Paused);
    assert_eq!(r.offer(), None);
    r.wait(SETTLE);
    assert_eq!(r.p.next_deadline(r.now), None, "asleep while paused");
    r.key(Key::Select);
    assert_eq!(r.p.phase, PlayState::Playing);
    assert_eq!(r.offer(), None);
    // back once the overlay is gone
    r.wait(OVERLAY_FOR);
    assert_eq!(r.offer(), Some(Offer::Next));
}

#[test]
fn an_episode_with_nothing_over_it_wakes_only_near_its_marks() {
    let mut r = episode(marks());
    r.play_to(s(10));
    // to just before the intro: one look, 2 s ahead of it
    let n = r.progresses();
    let woken = r.sleep(INTRO.0 - s(10) - Duration::from_millis(1));
    assert_eq!((woken, r.progresses() - n), (1, 1));
    assert!(!r.p.shows(r.now));
    // it wakes for the mark itself, and the button is there
    let t = r.p.next_deadline(r.now).expect("the mark");
    assert!(t <= r.now + Duration::from_millis(1), "{t:?} {:?}", r.now);
    r.wait(t - r.now);
    assert_eq!(r.offer(), Some(Offer::Intro));
    // past the intro, two hours to the credits: the same
    r.play_to(INTRO.1);
    let n = r.progresses();
    let woken = r.sleep(CREDITS - INTRO.1 - Duration::from_millis(1));
    assert_eq!((woken, r.progresses() - n), (1, 1));
    r.wait(Duration::from_millis(1));
    assert_eq!(r.offer(), Some(Offer::Next));
    // nothing to offer (both settings off): nothing asked, nothing waited for
    let mut r = episode(Marks {
        intro: None,
        next: None,
        ..marks()
    });
    let n = r.progresses();
    assert_eq!(r.p.next_deadline(r.now), None);
    assert_eq!(r.sleep(s(3600)), 0);
    assert_eq!(r.progresses(), n);
}

#[test]
fn a_stall_the_player_didnt_know_of_moves_the_mark_on() {
    let mut r = episode(marks());
    r.play_to(INTRO.0 - LOOK_BEFORE - s(1));
    // the core's clock stood still for 20 s: the look ahead finds it
    r.now += s(20);
    r.core.set_clock(Monotonic::from_duration(r.now));
    let progress = *r.p.progress().expect("asked before");
    let told = Progress {
        position: INTRO.0 - s(21),
        at: Monotonic::from_duration(r.now),
        ..progress
    };
    let (_, asked) = r.p.tick(r.now);
    assert_eq!(asked.len(), 1);
    let e = PlaybackEvent::Progress {
        session: S1,
        progress: told,
    };
    r.p.on_event(e, r.now);
    assert_eq!(r.offer(), None);
    assert_eq!(r.p.next_deadline(r.now), Some(r.now + s(21) - LOOK_BEFORE));
    // a clock that doesn't run: asked again every few seconds, never at every turn
    let e = PlaybackEvent::Progress {
        session: S1,
        progress: Progress {
            advancing: false,
            ..told
        },
    };
    r.p.on_event(e, r.now);
    assert_eq!(r.p.next_deadline(r.now), Some(r.now + LOOK_EVERY));
    // nor when the core refuses to say
    r.now += LOOK_EVERY;
    let (_, asked) = r.p.tick(r.now);
    assert_eq!(asked.len(), 1);
    assert_eq!(r.p.next_deadline(r.now), Some(r.now + LOOK_EVERY));
    assert!(r.p.tick(r.now).1.is_empty());
}

#[test]
fn the_card_counts_down_a_second_at_a_time_to_the_file_s_end() {
    let mut r = episode(marks());
    r.seek_to(CREDITS - s(10));
    r.play_to(CREDITS);
    assert_eq!(r.p.starts_in(), Some(90));
    // a minute as the loop runs: each second changes the card once, never back
    let (mut changes, mut was) = (0, 90);
    let end = r.now + s(60);
    let progress = r.progresses();
    while r.now < end {
        let t = r.p.next_deadline(r.now).expect("the next second");
        r.now = t.max(r.now);
        let e = r.core.advance(r.now - r.core.clock().as_duration());
        r.deliver(e);
        let (changed, asks) = r.p.tick(r.now);
        r.send(asks);
        let left = r.p.starts_in().expect("counting");
        assert!(left == was || left + 1 == was, "{was} then {left}");
        assert_eq!(changed, left != was);
        changes += usize::from(changed);
        was = left;
    }
    assert!((59..=61).contains(&changes), "{changes}");
    assert_eq!(was, 30);
    assert!(r.progresses() - progress <= 13, "every 5 s is enough");
    // answers a little apart don't take a second back; a seek does
    let progress = *r.p.progress().expect("asked before");
    let say = |r: &mut Rig, left: Duration| {
        let e = PlaybackEvent::Progress {
            session: S1,
            progress: Progress {
                position: DEFAULT_DURATION - left,
                at: Monotonic::from_duration(r.now),
                ..progress
            },
        };
        r.p.on_event(e, r.now);
        r.p.tick(r.now);
        r.p.starts_in()
    };
    assert_eq!(say(&mut r, s(30)), Some(30));
    assert_eq!(say(&mut r, s(30) + Duration::from_millis(80)), Some(30));
    assert_eq!(say(&mut r, s(30) + Duration::from_millis(700)), Some(31));
    assert_eq!(say(&mut r, s(12)), Some(12));
    assert_eq!(say(&mut r, Duration::ZERO), Some(0));
}

#[test]
fn every_key_is_safe_over_an_offer_in_every_state() {
    let mut r = episode(marks());
    for (i, a) in Key::ALL.iter().enumerate() {
        for b in Key::ALL.iter().skip(i % 5).step_by(3) {
            if r.ended {
                r = episode(marks());
            }
            if r.offer().is_none() {
                r.seek_to(if i % 2 == 0 { s(100) } else { CREDITS + s(1) });
            }
            r.key(*a);
            r.held(*b);
            r.wait(Duration::from_millis(150));
            if let Some(t) = r.p.next_deadline(r.now) {
                assert!(t >= r.now);
            }
        }
    }
}
