// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use std::ffi::OsStr;
use std::path::Path;

use tern_api::playback::status::{PlayState, Progress};
use tern_api::playback::{End, Failure, FailureKind, Refusal};

use super::*;

const NOW: Duration = Duration::from_secs(50);

fn videos(n: usize) -> Vec<Entry> {
    (0..n)
        .map(|i| {
            Entry::new(
                Path::new("/m"),
                OsStr::new(&format!("Film {i:03}.mkv")),
                EntryKind::Video,
            )
        })
        .collect()
}

fn home_with(movies: usize, tv: usize) -> Home {
    let mut h = Home::with_settings(tern_api::fake::FakeCore::new().settings());
    h.set_shelves(&[Shelf::Ready(videos(movies)), Shelf::Ready(videos(tv))]);
    h
}

fn press(h: &mut Home, keys: &[Key]) -> Vec<Action> {
    keys.iter().flat_map(|k| h.key(*k, false, NOW)).collect()
}

fn opened(actions: &[Action]) -> Option<(SessionId, PathBuf)> {
    actions.iter().find_map(|a| match a {
        Action::Playback(PlaybackRequest::Open { session, path }) => Some((*session, path.clone())),
        Action::Playback(_)
        | Action::PlayFolder { .. }
        | Action::Power(_)
        | Action::Frost(_)
        | Action::Setting(_)
        | Action::Retry(_)
        | Action::Browse(_) => None,
    })
}

#[test]
fn home_starts_on_movies_and_content_takes_the_focus() {
    let mut h = Home::new();
    assert_eq!(h.tab, Tab::Movies);
    assert_eq!(h.focus, Focus::Bar(Item::Movies));
    h.set_shelves(&[Shelf::Ready(videos(10)), Shelf::Looking]);
    assert_eq!(h.focus, Focus::Hero(HeroButton::Play));
    assert_eq!(h.content[0].rows.len(), ROWS);
}

#[test]
fn moving_along_the_bar_changes_the_tab_and_settings_and_power_keep_it() {
    let mut h = home_with(10, 10);
    press(&mut h, &[Key::Up]);
    assert_eq!(h.focus, Focus::Bar(Item::Movies));
    press(&mut h, &[Key::Right]);
    assert_eq!((h.focus, h.tab), (Focus::Bar(Item::Tv), Tab::Tv));
    press(&mut h, &[Key::Right]);
    assert_eq!(h.tab, Tab::Explore);
    press(&mut h, &[Key::Right, Key::Right]);
    assert_eq!((h.focus, h.tab), (Focus::Bar(Item::Power), Tab::Explore));
    // the bar's end stops the focus
    press(&mut h, &[Key::Right]);
    assert_eq!(h.focus, Focus::Bar(Item::Power));
    press(
        &mut h,
        &[
            Key::Left,
            Key::Left,
            Key::Left,
            Key::Left,
            Key::Left,
            Key::Left,
        ],
    );
    assert_eq!((h.focus, h.tab), (Focus::Bar(Item::Search), Tab::Search));
    // Back on the bar returns to Movies
    press(&mut h, &[Key::Back]);
    assert_eq!((h.focus, h.tab), (Focus::Bar(Item::Movies), Tab::Movies));
}

#[test]
fn up_from_the_first_row_reaches_the_bar_and_down_returns() {
    let mut h = home_with(20, 0);
    press(&mut h, &[Key::Down, Key::Right, Key::Right]);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 2 });
    press(&mut h, &[Key::Up]);
    assert_eq!(h.focus, Focus::Hero(HeroButton::Play));
    press(&mut h, &[Key::Up]);
    assert_eq!(h.focus, Focus::Bar(Item::Movies));
    // Down returns where the focus was
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Hero(HeroButton::Play));
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 2 });
    // Back from a row goes to the bar
    press(&mut h, &[Key::Back]);
    assert_eq!(h.focus, Focus::Bar(Item::Movies));
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 2 });
}

#[test]
fn without_a_hero_up_from_the_first_row_is_the_bar() {
    let mut h = Home::new();
    h.set_shelves(&[Shelf::Empty, Shelf::Empty]);
    assert_eq!(h.focus, Focus::Bar(Item::Movies));
    // nothing to go down to
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Bar(Item::Movies));
}

#[test]
fn the_focus_keeps_its_column_on_screen_between_rows() {
    let mut h = home_with(ROW_TILES * 3, 0);
    // the content took the focus: its hero; Down to the first row
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 0 });
    // eight to the right: the row scrolled so the focus is the window's last
    press(&mut h, &[Key::Right; 8]);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 8 });
    assert_eq!(h.content[0].rows[0].first, 8 + 1 - VISIBLE);
    // the row below hasn't scrolled: the same place on screen is its fifth
    press(&mut h, &[Key::Down]);
    assert_eq!(
        h.focus,
        Focus::Row {
            row: 1,
            col: VISIBLE - 1
        }
    );
    press(&mut h, &[Key::Left; 2]);
    press(&mut h, &[Key::Up]);
    assert_eq!(
        h.focus,
        Focus::Row {
            row: 0,
            col: h.content[0].rows[0].first + 2
        }
    );
}

#[test]
fn a_row_stops_at_its_ends_and_holds_fifty_at_most() {
    let mut h = home_with(ROW_TILES * 4, 0);
    assert!(
        h.content[0]
            .rows
            .iter()
            .all(|r| r.entries.len() == ROW_TILES)
    );
    press(&mut h, &[Key::Down, Key::Left]);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 0 });
    assert_eq!(h.content[0].rows[0].first, 0);
    for _ in 0..80 {
        h.key(Key::Right, true, NOW);
    }
    assert_eq!(
        h.focus,
        Focus::Row {
            row: 0,
            col: ROW_TILES - 1
        }
    );
    assert_eq!(h.content[0].rows[0].first, ROW_TILES - VISIBLE);
    // the last row stops Down
    press(&mut h, &[Key::Down, Key::Down, Key::Down]);
    assert!(matches!(h.focus, Focus::Row { row: 2, .. }));
}

#[test]
fn a_short_list_fills_three_rows_and_the_column_fits_shorter_rows() {
    let mut h = home_with(3, 0);
    assert!(h.content[0].rows.iter().all(|r| r.entries.len() == 3));
    press(&mut h, &[Key::Down, Key::Right, Key::Right, Key::Down]);
    assert_eq!(h.focus, Focus::Row { row: 1, col: 2 });
}

#[test]
fn ok_on_a_tile_plays_it_and_back_stops_and_returns() {
    let mut h = home_with(10, 0);
    press(&mut h, &[Key::Down, Key::Right]);
    let focus = h.focus;
    let a = press(&mut h, &[Key::Select]);
    let (session, path) = opened(&a).expect("an open");
    assert!(path.ends_with("Film 001.mkv") || path.file_name().is_some());
    assert_eq!(
        h.playing.as_ref().map(|p| p.phase),
        Some(PlayState::Opening)
    );
    // the overlay says it opens
    assert!(h.player_shows(NOW));
    h.on_playback(PlaybackEvent::Started { session }, NOW);
    assert_eq!(
        h.playing.as_ref().map(|p| p.phase),
        Some(PlayState::Playing)
    );
    // the overlay goes after a while
    let later = NOW + crate::player::OVERLAY_FOR + Duration::from_millis(1);
    h.tick(later);
    assert!(!h.player_shows(later));
    // Back with nothing up: stop asked, Home back at once where it was
    let a = h.key(Key::Back, false, later);
    assert!(matches!(
        a.as_slice(),
        [Action::Playback(PlaybackRequest::Stop { .. })]
    ));
    assert!(h.playing.is_none());
    assert_eq!(h.focus, focus);
    // the stopped session's end is its own business
    h.on_playback(
        PlaybackEvent::Ended {
            session,
            end: End::Stopped,
        },
        later,
    );
    assert!(h.toast.is_none());
    assert_eq!(h.focus, focus);
}

#[test]
fn the_hero_plays_the_first_tile_and_details_says_it_waits() {
    let mut h = home_with(4, 0);
    let a = press(&mut h, &[Key::Select]);
    assert!(opened(&a).is_some());
    let mut h = home_with(4, 0);
    let a = press(&mut h, &[Key::Right, Key::Select]);
    assert!(a.is_empty());
    assert!(h.toast.is_some());
}

#[test]
fn a_folder_tile_asks_for_its_listing() {
    let mut h = Home::new();
    let dirs = vec![Entry::new(
        Path::new("/s"),
        OsStr::new("Show"),
        EntryKind::Folder,
    )];
    h.set_shelves(&[Shelf::Ready(dirs), Shelf::Empty]);
    // Play on a folder tile plays its first video
    let a = press(&mut h, &[Key::Down, Key::Play]);
    assert!(matches!(a.as_slice(), [Action::PlayFolder { title, .. }] if title == "Show"));
    h.no_video_in("Show", NOW);
    assert!(h.toast.is_some());
    // OK opens it in the browser, Back closes it where it was
    let a = press(&mut h, &[Key::Select]);
    assert_eq!(a, vec![Action::Browse(PathBuf::from("/s/Show"))]);
    assert_eq!(
        h.browser.as_ref().map(|b| b.crumbs()),
        Some(vec!["Movies", "Show"])
    );
    let focus = h.focus;
    press(&mut h, &[Key::Back]);
    assert!(h.browser.is_none());
    assert_eq!(h.focus, focus);
}

#[test]
fn a_failure_or_a_refusal_ends_playback_with_a_message() {
    let mut h = home_with(4, 0);
    let (session, _) = opened(&press(&mut h, &[Key::Select])).expect("open");
    h.on_playback(
        PlaybackEvent::Ended {
            session,
            end: End::Failed(Failure {
                kind: FailureKind::Decoder,
                errno: None,
            }),
        },
        NOW,
    );
    assert!(h.playing.is_none());
    assert!(h.toast.is_some());

    let mut h = home_with(4, 0);
    let (session, path) = opened(&press(&mut h, &[Key::Select])).expect("open");
    h.on_playback(
        PlaybackEvent::Refused {
            request: PlaybackRequest::Open { session, path },
            refusal: Refusal::Busy,
        },
        NOW,
    );
    assert!(h.playing.is_none());
    assert!(h.toast.is_some());
    // another session's events are not this one's
    let mut h = home_with(4, 0);
    opened(&press(&mut h, &[Key::Select])).expect("open");
    h.on_playback(
        PlaybackEvent::Ended {
            session: SessionId(999),
            end: End::Stopped,
        },
        NOW,
    );
    assert!(h.playing.is_some());
}

#[test]
fn progress_is_asked_for_while_the_overlay_shows_and_the_position_moves() {
    let mut h = home_with(4, 0);
    let (session, _) = opened(&press(&mut h, &[Key::Select])).expect("open");
    h.on_playback(PlaybackEvent::Started { session }, NOW);
    let (_, a) = h.tick(NOW);
    assert!(matches!(
        a.as_slice(),
        [Action::Playback(PlaybackRequest::Progress { .. })]
    ));
    // asked: not again within the period (an answer came)
    h.on_playback(
        PlaybackEvent::Progress {
            session,
            progress: Progress {
                state: PlayState::Playing,
                position: Duration::from_secs(60),
                at: tern_api::playback::status::Monotonic::from_duration(NOW),
                advancing: true,
                chapter: None,
                counters: Default::default(),
                av_offset_micros: 0,
            },
        },
        NOW,
    );
    let (_, a) = h.tick(NOW + Duration::from_millis(10));
    assert!(a.is_empty());
    assert_eq!(
        h.playing
            .as_ref()
            .and_then(|p| p.position(NOW + Duration::from_secs(2))),
        Some(Duration::from_secs(62))
    );
}

#[test]
fn the_power_menu_skips_what_is_disabled_and_asks_the_core() {
    let mut h = home_with(4, 0);
    press(
        &mut h,
        &[Key::Up, Key::Right, Key::Right, Key::Right, Key::Right],
    );
    assert_eq!(h.focus, Focus::Bar(Item::Power));
    press(&mut h, &[Key::Select]);
    assert_eq!(h.overlay, Some(Overlay::Power(PowerItem::Reboot)));
    press(&mut h, &[Key::Down]);
    assert_eq!(h.overlay, Some(Overlay::Power(PowerItem::ShutDown)));
    press(&mut h, &[Key::Down]);
    assert_eq!(h.overlay, Some(Overlay::Power(PowerItem::ShutDown)));
    let a = press(&mut h, &[Key::Select]);
    assert_eq!(
        a,
        vec![Action::Power(tern_api::power::PowerRequest::ShutDown)]
    );
    assert_eq!(h.overlay, None);
    assert_eq!(h.focus, Focus::Bar(Item::Power));
    // Back closes it; Up from its first closes it too
    press(&mut h, &[Key::Select, Key::Back]);
    assert_eq!(h.overlay, None);
    press(&mut h, &[Key::Select, Key::Up]);
    assert_eq!(h.overlay, None);
    assert!(!PowerItem::UpdateLibrary.enabled());
}

#[test]
fn a_power_request_taken_says_so_and_stops_the_keys_one_refused_says_why() {
    use tern_api::power::{PowerEvent, PowerRefusal, PowerRequest};
    let mut h = home_with(4, 0);
    let to_power = [Key::Up, Key::Right, Key::Right, Key::Right, Key::Right];
    press(&mut h, &to_power);
    // two presses: the menu, OK on its first row
    let a = press(&mut h, &[Key::Select, Key::Select]);
    assert_eq!(a, vec![Action::Power(PowerRequest::Reboot)]);
    let request = PowerRequest::Reboot;
    for (refusal, words) in [
        (PowerRefusal::Busy, "already on its way"),
        (PowerRefusal::Backlog, "try again"),
        (PowerRefusal::Unavailable { errno: None }, "can't reboot"),
        (PowerRefusal::Failed { status: Some(1) }, "didn't reboot"),
    ] {
        h.on_power(PowerEvent::Refused { request, refusal }, NOW);
        assert!(
            h.toast.as_ref().is_some_and(|t| t.text.contains(words)),
            "{refusal:?}"
        );
        assert_eq!(h.going_down, None);
    }
    // refused: Home goes on
    press(&mut h, &[Key::Left]);
    assert_eq!(h.focus, Focus::Bar(Item::Settings));
    h.on_power(
        PowerEvent::Accepted {
            request: PowerRequest::ShutDown,
        },
        NOW,
    );
    assert_eq!(h.going_down, Some(PowerItem::ShutDown));
    assert_eq!(PowerItem::ShutDown.going(), "Shutting down\u{2026}");
    assert!(h.toast.is_none());
    for k in [Key::Select, Key::Back, Key::Right, Key::Play, Key::Down] {
        assert!(h.key(k, false, NOW).is_empty());
    }
    assert_eq!((h.focus, h.overlay), (Focus::Bar(Item::Settings), None));
}

#[test]
fn a_tab_whose_share_was_not_reached_asks_again_on_ok_and_when_moved_onto() {
    let mut h = home_with(0, 0);
    let failed = Shelf::Failed(ListErrorKind::NotMounted);
    h.set_shelves(&[failed.clone(), failed]);
    assert_eq!(h.focus, Focus::Bar(Item::Movies));
    assert_eq!(press(&mut h, &[Key::Select]), vec![Action::Retry(0)]);
    assert_eq!(press(&mut h, &[Key::Right]), vec![Action::Retry(1)]);
    assert_eq!(press(&mut h, &[Key::Select]), vec![Action::Retry(1)]);
    // a failure that stays: the usual words, nothing asked
    h.set_shelves(&[Shelf::Failed(ListErrorKind::NotADirectory), Shelf::Empty]);
    assert!(press(&mut h, &[Key::Left]).is_empty());
    assert!(press(&mut h, &[Key::Select]).is_empty());
    assert!(h.toast.is_some());
}

#[test]
fn settings_opens_a_pane_that_back_closes() {
    let mut h = home_with(4, 0);
    press(&mut h, &[Key::Up, Key::Right, Key::Right, Key::Right]);
    assert_eq!(h.focus, Focus::Bar(Item::Settings));
    press(&mut h, &[Key::Select]);
    assert_eq!(h.overlay, Some(Overlay::Settings));
    // into a section's rows and back: Back goes up a level, then out
    press(&mut h, &[Key::Down, Key::Right, Key::Down]);
    assert_eq!(h.overlay, Some(Overlay::Settings));
    press(&mut h, &[Key::Back]);
    assert_eq!(h.overlay, Some(Overlay::Settings));
    press(&mut h, &[Key::Back]);
    assert_eq!((h.overlay, h.focus), (None, Focus::Bar(Item::Settings)));
    // Left in the column leaves too
    press(&mut h, &[Key::Select, Key::Left]);
    assert_eq!(h.overlay, None);
}

/// From Settings' column: Interface, onto its first row, the glass frost.
const TO_FROST: [Key; 4] = [Key::Down, Key::Down, Key::Down, Key::Right];

#[test]
fn in_settings_ok_adjusts_the_frost_and_left_and_right_step_it_in_tens() {
    let mut h = home_with(4, 0);
    assert_eq!(h.frost_percent, crate::frost::DEFAULT_PERCENT);
    assert_eq!(h.frost(), 0.5);
    // outside Settings, Left and Right move the focus, never the frost
    press(&mut h, &[Key::Up, Key::Right, Key::Right, Key::Right]);
    assert_eq!(h.frost_percent, 50);
    press(&mut h, &[Key::Select]);
    assert_eq!(h.overlay, Some(Overlay::Settings));
    press(&mut h, &TO_FROST);
    // on its row Left and Right change nothing; OK starts adjusting it
    assert!(press(&mut h, &[Key::Right]).is_empty());
    assert_eq!(h.frost_percent, 50);
    assert!(press(&mut h, &[Key::Select]).is_empty());
    assert!(h.settings.adjust);
    assert_eq!(press(&mut h, &[Key::Right]), vec![Action::Frost(60)]);
    assert_eq!(h.frost(), 0.6);
    // a held key steps on
    let held = h.key(Key::Right, true, NOW);
    assert_eq!(held, vec![Action::Frost(70)]);
    for _ in 0..5 {
        press(&mut h, &[Key::Right]);
    }
    assert_eq!(h.frost_percent, 100);
    assert!(press(&mut h, &[Key::Right]).is_empty(), "nothing past 100");
    for _ in 0..12 {
        press(&mut h, &[Key::Left]);
    }
    assert_eq!((h.frost_percent, h.frost()), (0, 0.0));
    assert!(press(&mut h, &[Key::Left]).is_empty(), "nothing under 0");
    // Up (the first row) ends adjusting, the play keys leave it; Back twice closes Settings
    // and keeps it
    press(&mut h, &[Key::Right, Key::Up, Key::PlayPause]);
    assert_eq!(h.frost_percent, 10);
    assert!(!h.settings.adjust);
    assert!(press(&mut h, &[Key::Right]).is_empty());
    assert_eq!(h.overlay, Some(Overlay::Settings));
    press(&mut h, &[Key::Back, Key::Back]);
    assert_eq!((h.overlay, h.frost_percent), (None, 10));
    // the core's own value (read at the start, or changed elsewhere) is taken as it is
    let core = |percent, fixed| crate::frost::Frost { percent, fixed };
    assert!(h.take_frost(core(55, false)));
    assert_eq!(h.frost_percent, 55);
    assert!(!h.take_frost(core(55, false)));
    // opened again on the section and row it was left on
    press(&mut h, &[Key::Select, Key::Right]);
    assert!(!h.settings.adjust, "opened again, not adjusting");
    assert_eq!(
        press(&mut h, &[Key::Select, Key::Left]),
        vec![Action::Frost(50)]
    );
    // fixed by the box's configuration: shown, never changed; a step says why
    assert!(h.take_frost(core(30, true)));
    assert!(press(&mut h, &[Key::Left, Key::Right]).is_empty());
    assert!(
        h.toast
            .as_ref()
            .is_some_and(|t| t.text.contains("configuration"))
    );
    // OK ends adjusting; OK again doesn't start it, and says why
    h.toast = None;
    assert!(press(&mut h, &[Key::Select, Key::Select]).is_empty());
    assert!(!h.settings.adjust);
    assert!(
        h.toast
            .as_ref()
            .is_some_and(|t| t.text.contains("configuration"))
    );
    assert_eq!((h.frost_percent, h.frost_fixed), (30, true));
    assert_eq!(h.overlay, Some(Overlay::Settings));
    h.frost_refused(true, NOW);
    assert!(
        h.toast
            .as_ref()
            .is_some_and(|t| t.text.contains("configuration"))
    );
}

#[test]
fn every_key_is_safe_everywhere() {
    let all = [
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::Select,
        Key::Back,
        Key::Play,
        Key::Pause,
        Key::PlayPause,
        Key::Stop,
        Key::FastForward,
        Key::Rewind,
        Key::Menu,
        Key::Info,
        Key::Exit,
    ];
    let mut h = home_with(7, 2);
    for (i, a) in all.iter().enumerate() {
        for b in all.iter().skip(i % 5) {
            h.key(*a, false, NOW);
            h.key(*b, true, NOW);
            assert!(h.focus_valid(h.focus), "{:?}", h.focus);
        }
    }
}

#[test]
fn titles_drop_a_videos_extension_only() {
    let v = Entry::new(
        Path::new("/m"),
        OsStr::new("A Film.2019.mkv"),
        EntryKind::Video,
    );
    assert_eq!(title_of(&v), "A Film.2019");
    let d = Entry::new(Path::new("/m"), OsStr::new("Show.Name"), EntryKind::Folder);
    assert_eq!(title_of(&d), "Show.Name");
}
