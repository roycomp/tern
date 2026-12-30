// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A series on Home: its hero by OK on any of TV's tiles, its own screen by a hero's Details,
//! and in Continue while it waits for its next episode.

use std::sync::Arc;

use tern_api::library::{Date, ExploreList, Title};

use super::*;
use crate::clock::{Day, Today, Zone};
use crate::detail::Button;
use crate::options::Choice;
use crate::testing::{episode, films, home_with, show_answer, show_with, stock, waiting};

const NOW: Duration = Duration::from_secs(50);
const PLAY_BUTTON: Focus = Focus::Hero(HeroButton::Play);
const DETAILS: Focus = Focus::Hero(HeroButton::Details);

fn press(h: &mut Home, keys: &[Key]) -> Vec<Action> {
    keys.iter().flat_map(|k| h.key(*k, false, NOW)).collect()
}

fn date(year: u16, month: u8, day: u8) -> Date {
    Date { year, month, day }
}

/// Midday on `d`, in UTC.
fn on(d: Date) -> Option<Today> {
    Some(Today::at(Day::of(d).0 * 86_400 + 43_200, Arc::default()))
}

/// Home on TV with the focus on its hero, the core's Continue `next`, one recently added
/// `newest`; Friday 1 January 2027.
fn tv(next: Vec<lib::Item>, newest: Vec<lib::Item>) -> Home {
    let mut h = home_with(0, 0);
    h.set_today(on(date(2027, 1, 1)));
    stock(&mut h, Kind::Shows, next, newest, None);
    h.tab = Tab::Tv;
    h.focus = Focus::Hero(h.hero_first());
    h
}

/// Home on TV, its hero show 7, which waits for episode 3 on Monday 4 January.
fn tv_waiting() -> Home {
    tv(
        vec![waiting(502, 7, date(2027, 1, 4), None)],
        vec![episode(502, 7, 2)],
    )
}

fn toast(h: &Home) -> Option<&str> {
    h.toast.as_ref().map(|t| t.text.as_str())
}

/// What `actions` ask the library.
fn asked(actions: Vec<Action>) -> Vec<LibraryRequest> {
    actions
        .into_iter()
        .filter_map(|a| {
            if let Action::Library(r) = a {
                Some(r)
            } else {
                None
            }
        })
        .collect()
}

/// The core's answer to `show`'s episodes; whether it changed what shows (nothing plays).
fn answered(h: &mut Home, show: u64, own: lib::Item, seasons: Vec<lib::Season>) -> bool {
    let answer = show_answer(own, seasons);
    let (changed, out) = h.episodes_answered(lib::ShowId(show), answer, NOW);
    assert!(out.is_empty(), "{out:?}");
    changed
}

#[test]
fn details_of_a_show_in_progress_is_the_whole_series_never_the_episode() {
    let mut h = tv(vec![episode(503, 7, 3)], vec![episode(505, 7, 5)]);
    let out = press(&mut h, &[Key::Right, Key::Select]);
    assert_eq!(out, vec![Action::AskEpisodes(lib::ShowId(7))]);
    // at once, before the core answered: the show, nothing of the episode
    let page = h.detail.as_ref().expect("the series' screen");
    assert!(page.open && page.from_hero);
    assert_eq!(page.button, Button::Options);
    assert!(matches!(&page.item.title, Title::Show { name, .. } if name == "Show 7"));
    assert_eq!(
        words::overview(&page.item),
        Some("What the series is about.")
    );
    assert!(!words::hero_facts(&page.item).contains("S01"));
    assert_eq!(page.item.show_details, None);
    // nothing is asked of the episode's item in the meantime: no menu yet
    assert_eq!(page.own(), None);
    assert!(press(&mut h, &[Key::Select]).is_empty());
    assert!(h.detail.as_ref().is_some_and(|d| d.menu.is_none()));
    // the show's own item came: its menu, asked of that item
    let (own, seasons) = show_with(700, 7, 5, 2);
    assert!(answered(&mut h, 7, own.clone(), seasons));
    press(&mut h, &[Key::Select]);
    let menu = h.detail.as_ref().and_then(|d| d.menu.as_ref());
    assert_eq!(
        menu.map(|m| m.rows.clone()),
        Some(vec![Choice::Watched, Choice::Artwork, Choice::Remove])
    );
    assert_eq!(
        asked(press(&mut h, &[Key::Select])),
        vec![LibraryRequest::SetWatched {
            item: own.id,
            watched: true
        }]
    );
    assert_eq!(
        asked(press(&mut h, &[Key::Select, Key::Down, Key::Select])),
        vec![LibraryRequest::Artwork { item: own.id }]
    );
    press(&mut h, &[Key::Back]);
    // Back: the hero again, its episodes no longer followed
    assert_eq!(press(&mut h, &[Key::Back]), vec![Action::CloseEpisodes]);
    assert!(h.detail.is_none() && h.show_open().is_none());
    assert_eq!(h.focus, DETAILS);
}

#[test]
fn the_series_screen_plays_what_its_hero_does_and_goes_with_its_removal() {
    let mut mid = episode(502, 7, 2);
    mid.state.resume = Some(Duration::from_secs(600));
    let mut h = tv(vec![mid], vec![episode(505, 7, 5)]);
    press(&mut h, &[Key::Right, Key::Select]);
    let page = h.detail.clone().expect("the series' screen");
    let (word, item) = h.play_of(&page.item);
    assert_eq!((word, item.id), (RESUME, ItemId(502)));
    let out = asked(press(&mut h, &[Key::Left, Key::Select]));
    assert!(
        matches!(out.as_slice(), [LibraryRequest::Play { item, .. }] if *item == ItemId(502)),
        "{out:?}"
    );
    h.playing = None;
    // removed from its screen: the show's item, and its screen closes
    let (own, seasons) = show_with(700, 7, 5, 2);
    answered(&mut h, 7, own.clone(), seasons);
    let keys = [
        Key::Right,
        Key::Select,
        Key::Down,
        Key::Down,
        Key::Select,
        Key::Select,
    ];
    let out = press(&mut h, &keys);
    assert!(out.contains(&Action::CloseEpisodes));
    assert_eq!(asked(out), vec![LibraryRequest::Remove { item: own.id }]);
    assert!(h.detail.is_none() && h.show.is_none());
}

#[test]
fn episodes_on_the_series_screen_opens_them_and_back_returns_to_it() {
    let mut h = tv(vec![episode(503, 7, 3)], vec![episode(505, 7, 5)]);
    press(&mut h, &[Key::Right, Key::Select]);
    let (own, seasons) = show_with(700, 7, 5, 2);
    answered(&mut h, 7, own.clone(), seasons);
    // OK, Right, OK from the hero: at the episode to watch next, asked of nobody again
    assert!(press(&mut h, &[Key::Right]).is_empty());
    assert_eq!(h.detail.as_ref().map(|d| d.button), Some(Button::Episodes));
    assert!(press(&mut h, &[Key::Select]).is_empty());
    assert!(h.detail.is_none());
    let v = h.show.as_ref().expect("the episodes");
    assert_eq!((v.season, v.focus), (0, 2));
    assert_eq!(h.show_open(), Some(lib::ShowId(7)));
    // an episode marked there shows on the series' screen it returns to
    let mut seen = episode(703, 7, 3);
    seen.state.watched = true;
    assert!(h.item_changed(&seen));
    assert!(press(&mut h, &[Key::Back]).is_empty());
    let page = h.detail.as_ref().expect("the series' screen again");
    assert_eq!(page.button, Button::Episodes);
    assert_eq!(page.own(), Some(own.id));
    let watched = page.series.as_ref().map(|v| {
        let all = v.seasons.iter().flat_map(|s| s.episodes.iter());
        all.filter(|e| e.state.watched).count()
    });
    assert_eq!(watched, Some(3));
    // every episode removed in the episodes' view: neither comes back
    press(&mut h, &[Key::Select]);
    assert!(h.show.is_some());
    let keys = [Key::Up, Key::Up, Key::Up, Key::Left, Key::Select];
    press(&mut h, &keys);
    let menu = h.show.as_ref().and_then(|v| v.menu.as_ref());
    assert!(menu.is_some_and(|m| m.rows.contains(&Choice::Remove)));
    let out = press(&mut h, &[Key::Down, Key::Down, Key::Select, Key::Select]);
    assert!(out.contains(&Action::CloseEpisodes));
    assert_eq!(asked(out), vec![LibraryRequest::Remove { item: own.id }]);
    assert!(h.detail.is_none() && h.show.is_none() && h.page.is_none());
}

/// TV with a series of each kind on its tiles: in Continue show 1 in progress, show 2 at its
/// next episode, show 3 waiting for one; show 4 recently added, all of it watched; show 5
/// the best rated. The focus on Continue's first tile.
fn tv_tiles() -> Home {
    let mut mid = episode(101, 1, 2);
    mid.state.resume = Some(Duration::from_secs(600));
    let mut seen = episode(401, 4, 5);
    seen.state.watched = true;
    let mut h = home_with(0, 0);
    h.set_today(on(date(2027, 1, 1)));
    stock(
        &mut h,
        Kind::Shows,
        vec![
            mid,
            episode(202, 2, 4),
            waiting(301, 3, date(2027, 1, 4), None),
        ],
        vec![seen],
        Some(vec![show_with(500, 5, 3, 0).0]),
    );
    h.tab = Tab::Tv;
    h.focus = Focus::Row { row: 0, col: 0 };
    h
}

/// The hero of `h` on the tile the focus rests on.
fn follow(h: &mut Home) {
    h.tick(NOW);
    h.tick(NOW + HERO_FOLLOWS_AFTER);
}

#[test]
fn ok_on_any_tile_of_tv_brings_its_series_hero_down_and_back_returns_to_the_tile() {
    let tile = |row, col| Focus::Row { row, col };
    let cases = [
        (tile(0, 0), 1, RESUME, HeroButton::Play),
        (tile(0, 1), 2, CONTINUE, HeroButton::Play),
        (tile(0, 2), 3, CONTINUE, HeroButton::Details),
        (tile(0, 3), 4, PLAY, HeroButton::Play),
        (tile(1, 0), 5, PLAY, HeroButton::Play),
    ];
    for (at, show, word, lit) in cases {
        for followed in [true, false] {
            let mut h = tv_tiles();
            h.focus = at;
            if followed {
                follow(&mut h);
                assert_eq!(h.hero().and_then(|i| i.show), Some(lib::ShowId(show)));
            } else {
                // the hero still another's
                h.content[1].hero = Some(ItemId(if show == 1 { 202 } else { 101 }));
            }
            let out = press(&mut h, &[Key::Select]);
            assert_eq!(out, vec![Action::AskEpisodes(lib::ShowId(show))]);
            assert!(h.playing.is_none() && h.show.is_none());
            let d = h.detail.as_ref().expect("the series' hero");
            assert!(d.series.is_some() && !d.open && !d.from_hero, "{at:?}");
            // chosen before the hero followed it, it cross-fades, as a film's does
            assert_eq!(d.slides, followed, "{at:?}");
            assert_eq!(h.slid_down(), followed);
            assert_eq!(h.play_of(&d.item).0, word, "{at:?}");
            assert_eq!(h.lit_button(), Some(lit), "{at:?}");
            // Back: the tile it was opened from
            assert_eq!(press(&mut h, &[Key::Back]), vec![Action::CloseEpisodes]);
            assert!(h.detail.is_none() && !h.slid_down());
            assert_eq!(h.focus, at);
        }
    }
}

#[test]
fn the_series_hero_from_a_tile_plays_what_the_tile_does_and_opens_its_details() {
    // Resume on it: the episode in progress
    let mut h = tv_tiles();
    follow(&mut h);
    let out = asked(press(&mut h, &[Key::Select, Key::Select]));
    assert!(
        matches!(out.as_slice(), [LibraryRequest::Play { item, .. }] if *item == ItemId(101)),
        "{out:?}"
    );
    h.playing = None;
    // Right: Details, and no further while the details are shut (Episodes comes with them)
    press(&mut h, &[Key::Right, Key::Right]);
    let button = |h: &Home| h.detail.as_ref().map(|d| (d.button, d.open));
    assert_eq!(button(&h), Some((Button::Options, false)));
    assert!(press(&mut h, &[Key::Select]).is_empty());
    assert_eq!(button(&h), Some((Button::Options, true)));
    // its options and its episodes, as by a hero's Details; Back from them to the details
    let (own, seasons) = show_with(700, 1, 5, 1);
    assert!(answered(&mut h, 1, own, seasons));
    press(&mut h, &[Key::Select]);
    assert!(h.detail.as_ref().is_some_and(|d| d.menu.is_some()));
    press(&mut h, &[Key::Back, Key::Right, Key::Select]);
    assert!(h.show.is_some() && h.detail.is_none());
    assert!(h.slid_down(), "the tab's page stays where the hero left it");
    press(&mut h, &[Key::Back]);
    assert_eq!(button(&h), Some((Button::Episodes, true)));
    // Back: the hero, with no Episodes to have the focus; Back again: the tile
    assert!(press(&mut h, &[Key::Back]).is_empty());
    assert_eq!(button(&h), Some((Button::Options, false)));
    assert_eq!(h.lit_button(), Some(HeroButton::Details));
    assert_eq!(press(&mut h, &[Key::Back]), vec![Action::CloseEpisodes]);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 0 });
}

#[test]
fn the_play_key_on_a_tile_plays_and_what_is_no_series_plays_by_ok_too() {
    for key in [Key::Play, Key::PlayPause] {
        let mut h = tv_tiles();
        let out = asked(press(&mut h, &[key]));
        assert!(
            matches!(out.as_slice(), [LibraryRequest::Play { item, .. }] if *item == ItemId(101)),
            "{out:?}"
        );
        assert!(h.detail.is_none());
    }
    // a file not recognised: no show, no hero of one
    let mut h = tv_tiles();
    let mut unknown = films(900, 1).remove(0);
    unknown.title = Title::Unknown {
        name: "clip 0042".to_string(),
    };
    h.rows_answered(Kind::Shows, lib::Row::RecentlyAdded, Ok(vec![unknown]));
    h.focus = Focus::Row { row: 0, col: 3 };
    follow(&mut h);
    let out = asked(press(&mut h, &[Key::Select]));
    assert!(
        matches!(out.as_slice(), [LibraryRequest::Play { item, .. }] if *item == ItemId(900)),
        "{out:?}"
    );
    assert!(h.detail.is_none());
}

/// The items `out` asks the core to play.
fn plays(out: &[Action]) -> Vec<ItemId> {
    out.iter()
        .filter_map(|a| {
            if let Action::Library(LibraryRequest::Play { item, .. }) = a {
                Some(*item)
            } else {
                None
            }
        })
        .collect()
}

/// TV with show 4 recently added, by its fifth episode (item 401), and not in Continue; the
/// focus where its Play is `at`: on the hero, on its tile, or on its screen's hero, whose
/// episodes are not answered yet. The key that plays there.
fn newest(at: usize) -> (Home, Key) {
    let mut h = tv_tiles();
    h.focus = Focus::Row { row: 0, col: 3 };
    follow(&mut h);
    let key = [Key::Select, Key::Play, Key::Select][at];
    match at {
        0 => h.focus = PLAY_BUTTON,
        1 => {}
        _ => {
            press(&mut h, &[Key::Select]);
            assert!(h.detail.as_ref().is_some_and(|d| d.own().is_none()));
        }
    }
    (h, key)
}

#[test]
fn play_on_a_whole_series_waits_for_its_show_s_own_item_and_plays_that_never_the_newest() {
    let show = lib::ShowId(4);
    let (own, seasons) = show_with(700, 4, 5, 0);
    let answer = || show_answer(own.clone(), seasons.clone());
    for at in 0..3 {
        let (mut h, key) = newest(at);
        let word = |h: &Home| h.hero_play().map(|(w, _)| w);
        assert_eq!(word(&h), Some(PLAY));
        // its screen asked as it opened; the others ask now
        let out = press(&mut h, &[key]);
        let asks = [vec![Action::AskEpisodes(show)], Vec::new()];
        assert_eq!(out, asks[usize::from(at == 2)], "{at}");
        assert!(h.playing.is_none() && toast(&h).is_none());
        assert_eq!(word(&h), Some(PLAY));
        // again while it waits, held, or a key that does nothing: asked once
        assert!(press(&mut h, &[key, Key::Play, Key::Red]).is_empty());
        assert!(h.key(key, true, NOW).is_empty());
        // another show's answer is not its
        let (other, theirs) = show_with(800, 9, 2, 0);
        let not_its = h.episodes_answered(lib::ShowId(9), show_answer(other, theirs), NOW);
        assert_eq!(not_its, (false, Vec::new()));
        let (changed, out) = h.episodes_answered(show, answer(), NOW);
        assert!(changed);
        assert_eq!(plays(&out), [own.id], "{at}");
        assert!(h.playing.is_some());
        // no screen opened by it, and only once
        assert_eq!((h.detail.is_some(), h.show.is_some()), (at == 2, false));
        h.playing = None;
        assert!(h.episodes_answered(show, answer(), NOW).1.is_empty());
    }
    // known already: at once, on its screen and on a tile of the best rated
    let (mut h, _) = newest(2);
    assert!(h.episodes_answered(show, answer(), NOW).0);
    assert_eq!(plays(&press(&mut h, &[Key::Select])), [own.id]);
    let mut h = tv_tiles();
    h.focus = Focus::Row { row: 1, col: 0 };
    assert_eq!(plays(&press(&mut h, &[Key::Play])), [ItemId(500)]);
    // come into Continue since: its episode there
    let (mut h, key) = newest(0);
    press(&mut h, &[key]);
    h.rows_answered(
        Kind::Shows,
        lib::Row::Continue,
        Ok(vec![episode(403, 4, 3)]),
    );
    let (_, out) = h.episodes_answered(show, answer(), NOW);
    assert_eq!(plays(&out), [ItemId(403)]);
}

#[test]
fn a_play_that_waits_is_let_go_by_any_other_key_that_acts() {
    let show = lib::ShowId(4);
    let (own, seasons) = show_with(700, 4, 5, 0);
    let close = Action::CloseEpisodes;
    let ask = Action::AskEpisodes(show);
    // where it was pressed, the key, what that asks
    let cases = [
        (0, Key::Back, vec![close.clone()]),
        (0, Key::Right, vec![close.clone()]),
        (0, Key::Down, vec![close.clone()]),
        (1, Key::Back, vec![close.clone()]),
        (1, Key::Left, vec![close.clone()]),
        // its screen opened by OK asks for itself
        (1, Key::Select, vec![ask]),
        (2, Key::Back, vec![close]),
        (2, Key::Right, Vec::new()),
    ];
    for (at, key, asks) in cases {
        let (mut h, play) = newest(at);
        press(&mut h, &[play]);
        assert_eq!(press(&mut h, &[key]), asks, "{at} {key:?}");
        let open = h.detail.is_some();
        let answer = show_answer(own.clone(), seasons.clone());
        let (changed, out) = h.episodes_answered(show, answer, NOW);
        assert_eq!((changed, out), (open, Vec::new()), "{at} {key:?}");
        assert!(h.playing.is_none() && toast(&h).is_none());
        assert_eq!(h.detail.is_some(), open);
    }
    // Left on the hero's Play: the hero before it
    let (mut h, play) = newest(0);
    let before = h.hero().map(|i| i.id);
    h.content[1].rot.history = vec![ItemId(101), ItemId(401)];
    h.content[1].rot.at = 1;
    press(&mut h, &[play, Key::Left]);
    assert_ne!(h.hero().map(|i| i.id), before);
    let answer = show_answer(own, seasons);
    assert_eq!(h.episodes_answered(show, answer, NOW), (false, Vec::new()));
}

#[test]
fn a_series_whose_episodes_can_t_be_had_says_why_it_doesn_t_play() {
    let show = lib::ShowId(4);
    for at in 0..3 {
        let (mut h, key) = newest(at);
        press(&mut h, &[key]);
        let failed = Err(LibraryError::NoSuchItem);
        assert_eq!(h.episodes_answered(show, failed, NOW), (true, Vec::new()));
        let why = "Couldn't play Show 4: it is no longer in the library";
        assert_eq!(toast(&h), Some(why), "{at}");
        assert!(h.playing.is_none());
        // pressed again, asked again: its screen too
        assert_eq!(press(&mut h, &[key]), [Action::AskEpisodes(show)]);
    }
}

#[test]
fn the_hero_says_the_whole_series_but_on_continue() {
    let h = tv_tiles();
    let rows = &h.shown().expect("TV").rows;
    let says: Vec<Vec<bool>> = rows
        .iter()
        .map(|r| r.items.iter().map(|i| h.says_series(i)).collect())
        .collect();
    assert_eq!(says, [vec![false, false, false, true], vec![true]]);
    // Movies' never: a film is itself
    assert!(!h.says_series(&films(1, 1)[0]));
}

#[test]
fn a_series_waiting_for_its_next_episode_is_never_played_for_it() {
    let line = "Next episode Monday";
    let mut h = tv_waiting();
    assert_eq!(h.hero().and_then(|i| h.waits(i)).as_deref(), Some(line));
    assert_eq!(h.hero_play().map(|(w, _)| w), Some(CONTINUE));
    // the greyed button never has the focus: from the bar, from the row, Left on Details
    assert_eq!(h.focus, DETAILS);
    press(&mut h, &[Key::Left]);
    assert_eq!(h.focus, DETAILS);
    press(&mut h, &[Key::Up, Key::Down]);
    assert_eq!(h.focus, DETAILS);
    press(&mut h, &[Key::Down, Key::Up]);
    assert_eq!(h.focus, DETAILS);
    // the Play keys on the hero and on its tile say when it comes, and play nothing
    assert!(press(&mut h, &[Key::Play]).is_empty());
    assert_eq!(toast(&h), Some(line));
    h.toast = None;
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 0 });
    assert!(press(&mut h, &[Key::PlayPause]).is_empty());
    assert_eq!(toast(&h), Some(line));
    // OK on the tile: its hero, the focus on Details, where the Play keys say the same
    h.toast = None;
    let out = press(&mut h, &[Key::Select]);
    assert_eq!(out, vec![Action::AskEpisodes(lib::ShowId(7))]);
    assert_eq!(h.lit_button(), Some(HeroButton::Details));
    press(&mut h, &[Key::Left]);
    assert_eq!(h.lit_button(), Some(HeroButton::Details));
    assert!(press(&mut h, &[Key::Play]).is_empty());
    assert_eq!(toast(&h), Some(line));
    press(&mut h, &[Key::Back, Key::Up]);
    // its own screen: Play greyed there too
    h.toast = None;
    press(&mut h, &[Key::Select]);
    assert!(h.page_waits());
    press(&mut h, &[Key::Left, Key::Left]);
    assert_eq!(h.lit_button(), Some(HeroButton::Details));
    assert!(press(&mut h, &[Key::Play]).is_empty());
    assert_eq!(toast(&h), Some(line));
    assert!(h.playing.is_none());
    press(&mut h, &[Key::Right]);
    assert_eq!(h.lit_button(), Some(HeroButton::More));
}

#[test]
fn an_episode_that_came_gives_the_button_back_and_one_waited_for_takes_the_focus_off_it() {
    let mut h = tv_waiting();
    // episode 3 is on the box: Continue plays it
    h.rows_answered(
        Kind::Shows,
        lib::Row::Continue,
        Ok(vec![episode(503, 7, 3)]),
    );
    assert_eq!(h.hero().and_then(|i| h.waits(i)), None);
    press(&mut h, &[Key::Left]);
    assert_eq!(h.focus, PLAY_BUTTON);
    // and watched, with nothing after it: the focus leaves the button that can't act
    h.rows_answered(
        Kind::Shows,
        lib::Row::Continue,
        Ok(vec![waiting(502, 7, date(2027, 1, 4), None)]),
    );
    assert_eq!(h.focus, DETAILS);
    // the item told of again (its artwork came) doesn't say what it waits for: kept
    let mut again = episode(502, 7, 2);
    again.state.watched = true;
    again.year = Some(2024);
    assert!(h.item_changed(&again));
    assert!(h.hero().and_then(|i| h.waits(i)).is_some());
    // marked unwatched, there is something to play
    again.state.watched = false;
    h.item_changed(&again);
    assert_eq!(h.hero().and_then(|i| h.waits(i)), None);
}

#[test]
fn the_heroes_stepped_back_through_put_the_focus_on_what_each_has() {
    let mut h = tv(
        vec![waiting(502, 7, date(2027, 1, 4), None), episode(601, 8, 1)],
        vec![episode(601, 8, 1), episode(502, 7, 2)],
    );
    // whichever is first, step on to the other and back
    let waits = |h: &Home| h.hero().and_then(|i| h.waits(i)).is_some();
    let first = |h: &Home| if waits(h) { DETAILS } else { PLAY_BUTTON };
    let was = waits(&h);
    assert_eq!(h.focus, first(&h));
    h.focus = DETAILS;
    press(&mut h, &[Key::Right]);
    assert_ne!(waits(&h), was);
    h.focus = first(&h);
    press(&mut h, &[Key::Left]);
    assert_eq!(waits(&h), was);
    assert_eq!(h.focus, first(&h));
}

#[test]
fn when_it_comes_changes_as_the_day_does() {
    let mut h = tv_waiting();
    let says = |h: &Home| h.hero().and_then(|i| h.waits(i)).unwrap_or_default();
    assert_eq!(says(&h), "Next episode Monday");
    assert!(!h.set_today(on(date(2027, 1, 1))), "the same day");
    for (day, line) in [
        (date(2027, 1, 3), "Next episode tomorrow"),
        (date(2027, 1, 4), "Next episode today"),
        (date(2027, 1, 5), "Episode 3 came out Monday"),
    ] {
        assert!(h.set_today(on(day)));
        assert_eq!(says(&h), line);
    }
    // by the air time, in a zone east of UTC: 23:30 UTC on Sunday is Monday there
    let zone = Arc::new(Zone::of_rule("CET-1CEST,M3.5.0,M10.5.0/3"));
    let air = Day::of(date(2027, 1, 3)).0 * 86_400 + 84_600;
    let at = u64::try_from(air).ok();
    let item = waiting(502, 7, date(2027, 1, 3), at);
    h.rows_answered(Kind::Shows, lib::Row::Continue, Ok(vec![item]));
    // 22:59 UTC is still Sunday there, 23:00 already Monday
    let midnight = Day::of(date(2027, 1, 3)).0 * 86_400 + 82_800;
    h.set_today(Some(Today::at(midnight - 60, zone.clone())));
    assert_eq!(says(&h), "Next episode tomorrow");
    assert!(h.set_today(Some(Today::at(midnight, zone))));
    assert_eq!(says(&h), "Next episode today");
}

#[test]
fn explore_s_hero_and_search_know_a_series_that_waits() {
    let mut h = tv_waiting();
    let e = crate::testing::explored(Kind::Shows, 9_007, Some(700));
    h.tab = Tab::Explore;
    h.focus = Focus::Bar(Item::Explore);
    h.explore.move_half(1);
    let list = lib::Explore {
        items: vec![e.clone()],
        by: None,
        refreshing: false,
    };
    h.explore_answered(ExploreList::PopularShows, Ok(list));
    // by its TMDB id before its item is here, by its show then
    for known in [false, true] {
        if known {
            h.item_answered(&show_with(700, 7, 2, 2).0, NOW);
        }
        assert_eq!(h.explore_waits(&e).as_deref(), Some("Next episode Monday"));
        // from the switch, then from the poster
        if known {
            press(&mut h, &[Key::Up]);
        } else {
            h.focus = Focus::Explore(ExploreAt::Switch);
            press(&mut h, &[Key::Down]);
        }
        assert_eq!(h.focus, DETAILS, "its item known: {known}");
        h.toast = None;
        assert!(press(&mut h, &[Key::Play]).is_empty());
        assert_eq!(toast(&h), Some("Next episode Monday"));
        // on its poster too
        h.toast = None;
        press(&mut h, &[Key::Down, Key::Play]);
        assert!(h.playing.is_none());
        assert_eq!(toast(&h), Some("Next episode Monday"));
    }
    // its Details: the series' screen
    press(&mut h, &[Key::Up]);
    let out = press(&mut h, &[Key::Select]);
    assert_eq!(out, vec![Action::AskEpisodes(lib::ShowId(7))]);
    assert!(h.detail.as_ref().is_some_and(|d| d.series.is_some()));
}
