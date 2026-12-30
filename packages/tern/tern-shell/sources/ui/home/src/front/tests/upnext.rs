// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Up next and Skip intro through the front and the API's fake core, whose episodes have an
//! intro, credits and a next one: the frames drawn (none with nothing over the video), the
//! next episode played in this one's place, and its refusal.

use tern_api::fake::DEFAULT_DURATION;
use tern_api::library::fake::{CREDITS, INTRO};
use tern_api::library::{LibraryError, LibraryEvent};
use tern_api::playback::status::Monotonic;
use tern_api::playback::{End, PlaybackEvent, SessionId};

use super::*;
use crate::player::{Offer, Player};

/// The fake's show: its first episode, its second (in progress) and its last.
const FIRST: ItemId = ItemId(5);
const SECOND: ItemId = ItemId(6);
const LAST: ItemId = ItemId(7);

fn player(r: &Rig) -> &Player {
    r.front.home.playing.as_ref().expect("a file plays")
}

fn offer(r: &Rig) -> Option<Offer> {
    player(r).offer(r.now())
}

impl Rig {
    /// The fake library's item played, its opening's overlay gone.
    fn plays(item: ItemId) -> Rig {
        let mut r = Rig::new();
        r.stock();
        r.rest();
        r.core.set_clock(Monotonic::from_duration(r.now()));
        let i = r.core.library().item(item).expect("the episode");
        let now = r.now();
        let asks = r.front.home.play_item(&i, now);
        r.front.act(asks);
        r.goes_on();
        r
    }

    /// The file asked for opens and plays, the overlay goes.
    fn goes_on(&mut self) {
        self.turn();
        self.pass(tern_api::fake::OPEN_TIME);
        self.pass(crate::player::OVERLAY_FOR);
        for _ in 0..40 {
            self.pass(Duration::from_millis(17));
        }
        assert_eq!(offer(self), None);
        assert!(self.front.hidden(), "nothing over the video");
    }

    /// The display's clock and the core's on together, a turn after.
    fn pass(&mut self, dt: Duration) {
        self.display.advance(dt);
        let e = self.core.advance(dt);
        self.events(e);
        self.turn();
    }

    /// The loop for `dt` as it sleeps; how many times it woke.
    fn sleeps(&mut self, dt: Duration) -> usize {
        let end = self.now() + dt;
        let mut woken = 0;
        while self.now() < end {
            let wait = self.front.wait(self.now());
            self.pass(wait.min(end - self.now()).max(Duration::from_micros(1)));
            woken += 1;
        }
        woken
    }

    fn at(&self) -> Duration {
        player(self).position(self.now()).expect("the position")
    }

    /// On to `at` in the file, in one step.
    fn on_to(&mut self, at: Duration) {
        self.pass(at.checked_sub(self.at()).expect("ahead"));
        self.turn();
    }

    fn plays_asked(&self) -> Vec<(SessionId, ItemId)> {
        let of = |q: &Request| {
            if let Request::Library(LibraryRequest::Play { session, item }) = q {
                Some((*session, *item))
            } else {
                None
            }
        };
        self.core.requests().iter().filter_map(of).collect()
    }
}

#[test]
fn an_episode_with_nothing_over_it_draws_no_frame_until_its_marks() {
    let mut r = Rig::plays(FIRST);
    let (n, rests) = (r.frames(), r.log.borrow().rests.len());
    // from here to the intro, asleep
    let to = INTRO.0 - r.at() - Duration::from_millis(5);
    let woken = r.sleeps(to);
    assert_eq!(r.frames(), n, "no frame");
    assert!(r.front.hidden() && !r.front.busy());
    let idle = usize::try_from(to.as_millis() / IDLE_WAIT.as_millis()).unwrap_or(0);
    assert!(woken <= idle + 5, "{woken} turns, {idle} of an idle loop");
    // the button: drawn as it fades in, then still
    r.sleeps(Duration::from_millis(5));
    assert_eq!(offer(&r), Some(Offer::Intro));
    r.sleeps(Duration::from_secs(1));
    assert!(!r.front.hidden());
    let shown = r.frames();
    assert!(shown > n + 5, "it faded in: {}", shown - n);
    r.sleeps(Duration::from_secs(20));
    assert_eq!(r.frames(), shown, "still while it waits");
    // it goes by itself, and the plane with it
    r.on_to(INTRO.1);
    r.sleeps(Duration::from_secs(1));
    assert!(r.front.hidden());
    // two hours to the credits: nothing drawn
    let n = r.frames();
    r.sleeps(DEFAULT_DURATION - CREDITS - r.at() - Duration::from_millis(5));
    assert_eq!(r.frames(), n);
    assert_eq!(offer(&r), None);
    r.sleeps(Duration::from_millis(5));
    assert_eq!(offer(&r), Some(Offer::Next));
    assert!(r.log.borrow().rests.len() <= rests + 3);
}

#[test]
fn the_card_draws_a_frame_a_second_at_most() {
    let mut r = Rig::plays(FIRST);
    r.on_to(DEFAULT_DURATION - CREDITS);
    r.sleeps(Duration::from_secs(2));
    assert_eq!(offer(&r), Some(Offer::Next));
    let n = r.frames();
    r.sleeps(Duration::from_secs(20));
    let drawn = r.frames() - n;
    assert!((19..=21).contains(&drawn), "{drawn} frames in 20 s");
}

#[test]
fn ok_on_the_card_plays_the_next_under_a_new_session_with_no_trip_home() {
    let mut r = Rig::plays(FIRST);
    r.on_to(DEFAULT_DURATION - CREDITS);
    r.sleeps(Duration::from_secs(1));
    assert_eq!(r.plays_asked(), [(SessionId(1), FIRST)]);
    r.key(Key::Select);
    // the next one's heading at once, its overlay opening
    let p = player(&r);
    assert_eq!(p.session, SessionId(2));
    assert_eq!(p.heading.item, Some(SECOND));
    let line = p.heading.line.as_deref().expect("its line");
    assert!(line.starts_with("S01E02"), "{line}");
    assert!(p.overlay_visible(r.now()));
    r.frame();
    assert_eq!(
        r.plays_asked(),
        [(SessionId(1), FIRST), (SessionId(2), SECOND)]
    );
    // the old session's end (`Replaced`) is nobody's any more: never Home between them
    assert_eq!(player(&r).session, SessionId(2));
    assert!(r.front.home.toast.is_none());
    let clear = |r: &Rig| r.log.borrow().frames.last().map(|f| f.2);
    assert_eq!(clear(&r), Some(true));
    r.goes_on();
    assert_eq!(
        player(&r).phase,
        tern_api::playback::status::PlayState::Playing
    );
}

#[test]
fn an_episode_played_to_its_end_goes_on_to_the_next_and_the_last_one_home() {
    // straight to the end: the card never seen
    let mut r = Rig::plays(FIRST);
    r.pass(DEFAULT_DURATION);
    assert_eq!(player(&r).heading.item, Some(SECOND));
    r.frame();
    r.goes_on();
    // its own marks: the third follows it, by itself too
    r.pass(DEFAULT_DURATION);
    assert_eq!(player(&r).heading.item, Some(LAST));
    r.goes_on();
    r.pass(DEFAULT_DURATION);
    assert!(r.front.home.playing.is_none(), "none follows the last");
    let played: Vec<ItemId> = r.plays_asked().into_iter().map(|(_, i)| i).collect();
    assert_eq!(played, [FIRST, SECOND, LAST]);
    // put away: Home, as before
    let mut r = Rig::plays(FIRST);
    r.on_to(DEFAULT_DURATION - CREDITS);
    r.key(Key::Back);
    r.pass(CREDITS);
    assert!(r.front.home.playing.is_none());
    assert_eq!(r.plays_asked().len(), 1);
}

#[test]
fn a_next_episode_the_core_refuses_goes_home_with_the_message() {
    let mut r = Rig::plays(FIRST);
    let now = r.now();
    let ended = PlaybackEvent::Ended {
        session: SessionId(1),
        end: End::Finished,
    };
    let actions = r.front.home.on_playback(ended, now);
    r.front.act(actions);
    let p = player(&r);
    let (session, title) = (p.session, p.title.clone());
    let refused = LibraryEvent::Refused {
        request: LibraryRequest::Play {
            session,
            item: SECOND,
        },
        refusal: LibraryError::Missing,
    };
    r.next(Next::Event(CoreEvent::Library(refused)));
    assert!(r.front.home.playing.is_none());
    let toast = r.front.home.toast.as_ref().expect("why");
    assert!(
        toast.text.starts_with(&format!("Couldn't play {title}")),
        "{}",
        toast.text
    );
}

#[test]
fn the_settings_switched_off_leave_the_offers_out() {
    use tern_api::settings::{SettingsId, SettingsRequest};
    let mut r = Rig::new();
    for (id, key) in [(1, "player.up_next"), (2, "player.skip_intro")] {
        r.core.send(Request::Settings(SettingsRequest::Set {
            id: SettingsId(id),
            key: SettingKey::new(key),
            value: Value::Switch(false),
        }));
    }
    r.core.set_clock(Monotonic::from_duration(r.now()));
    let i = r.core.library().item(FIRST).expect("the episode");
    let now = r.now();
    let asks = r.front.home.play_item(&i, now);
    r.front.act(asks);
    r.goes_on();
    let n = r.frames();
    r.sleeps(INTRO.0 + Duration::from_secs(10) - r.at());
    r.on_to(DEFAULT_DURATION - Duration::from_secs(5));
    assert_eq!((offer(&r), r.frames()), (None, n));
    r.pass(CREDITS);
    assert!(r.front.home.playing.is_none(), "Home, as before");
}

#[test]
fn the_next_one_s_still_is_asked_before_the_card_shows() {
    let mut r = Rig::plays(FIRST);
    let asked = |r: &Rig| {
        let next = r.core.library().item(SECOND).expect("the episode");
        let art = next.artwork.expect("matched");
        let still = art.still.or(art.backdrop).expect("its still");
        let of = |q: &Request| {
            matches!(q, Request::Library(LibraryRequest::Picture { picture, .. })
                if *picture == still)
        };
        r.core.requests().iter().filter(|q| of(q)).count()
    };
    let before = asked(&r);
    assert!(before > 0, "while nothing shows");
    let uploads = r.log.borrow().uploads.len();
    r.on_to(DEFAULT_DURATION - CREDITS);
    r.sleeps(Duration::from_secs(2));
    assert_eq!(
        asked(&r),
        before,
        "the same picture, not another size of it"
    );
    assert_eq!(r.log.borrow().uploads.len(), uploads + 1);
}
