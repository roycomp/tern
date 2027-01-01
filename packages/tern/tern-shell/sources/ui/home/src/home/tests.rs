// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use std::ffi::OsStr;
use std::path::Path;

use tern_api::library::{self as lib, ItemId, Kind, LibraryError, ScanCounts, Sort};
use tern_api::playback::status::{PlayState, Progress};
use tern_api::playback::{End, Failure, FailureKind};

use super::*;
use crate::frost::HERO_DEFAULT;
use crate::testing::{fake_core, fake_home, films, home_with, started, stock, two_versions};

const NOW: Duration = Duration::from_secs(50);

fn press(h: &mut Home, keys: &[Key]) -> Vec<Action> {
    keys.iter().flat_map(|k| h.key(*k, false, NOW)).collect()
}

/// The library item a key played: its session and id (the core is asked to play it, then
/// `Play`).
fn played(actions: &[Action]) -> Option<(SessionId, ItemId)> {
    match actions {
        [
            Action::Library(LibraryRequest::Play { session, item }),
            Action::Playback(PlaybackRequest::Play { session: s }),
        ] if s == session => Some((*session, *item)),
        _ => None,
    }
}

#[test]
fn home_starts_on_movies_and_the_focus_stays_on_the_bar() {
    let mut h = Home::new();
    assert_eq!(h.tab, Tab::Movies);
    assert_eq!(h.focus, Focus::Bar(Item::Movies));
    assert_eq!(h.content[0].state(None), ShelfState::Loading);
    // content arriving leaves the focus on the bar's Movies: the hero cycles freely
    h.rows_answered(Kind::Films, lib::Row::RecentlyAdded, Ok(films(1, 10)));
    assert!(h.hero().is_some());
    assert_eq!(h.focus, Focus::Bar(Item::Movies));
    let first = h.hero().map(|i| i.id);
    h.tick(HERO_DEFAULT + Duration::from_millis(1));
    assert_ne!(h.hero().map(|i| i.id), first);
    assert_eq!(h.focus, Focus::Bar(Item::Movies));
    stock(&mut h, Kind::Films, Vec::new(), films(1, 10), None);
    assert_eq!(h.focus, Focus::Hero(HeroButton::Play));
    // Resume is empty and the year's best not yet: one row, Recently added
    let rows: Vec<lib::Row> = h.content[0].rows.iter().map(|r| r.which).collect();
    assert_eq!(rows, vec![lib::Row::RecentlyAdded]);
    assert_eq!(h.content[0].rows[0].title, "Recently added");
    // later answers leave the focus where it is
    h.rows_answered(Kind::Films, lib::Row::RecentlyAdded, Ok(films(1, 11)));
    assert_eq!(h.focus, Focus::Hero(HeroButton::Play));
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
fn an_empty_library_has_no_hero_and_says_so_or_that_it_scans() {
    let mut h = Home::new();
    stock(&mut h, Kind::Films, Vec::new(), Vec::new(), None);
    assert_eq!(h.focus, Focus::Bar(Item::Movies));
    assert_eq!(h.content[0].state(None), ShelfState::Empty);
    // nothing to go down to
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Bar(Item::Movies));
    // a scan runs: its counts shown, and shown again as they come
    let c = ScanCounts {
        files: 12,
        ..ScanCounts::default()
    };
    assert!(h.scanning(c, Duration::ZERO));
    assert_eq!(
        h.content[0].state(h.scan.as_ref()),
        ShelfState::Scanning(&c)
    );
    h.scanned(c, NOW);
    assert!(h.toast.is_none(), "a scan of the core's own is not said");
    // no library at all: why, plainly
    h.rows_answered(
        Kind::Films,
        lib::Row::RecentlyAdded,
        Err(LibraryError::NoLibrary),
    );
    assert_eq!(
        h.content[0].state(None),
        ShelfState::Failed(LibraryError::NoLibrary)
    );
    // a shelf with rows doesn't show the scan
    let mut h = home_with(3, 0);
    assert!(!h.scanning(c, Duration::ZERO));
}

#[test]
fn the_focus_keeps_its_column_on_screen_between_rows() {
    let mut h = Home::with_settings(tern_api::fake::FakeCore::new().settings());
    stock(
        &mut h,
        Kind::Films,
        Vec::new(),
        films(100, ROW_TILES),
        Some(films(200, ROW_TILES)),
    );
    // the content took the focus: its hero; Down to the first row
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 0 });
    // eight to the right: the row scrolled so the focus is the window's last
    press(&mut h, &[Key::Right; 8]);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 8 });
    assert_eq!(h.content[0].rows[0].first, 8 + 1 - VISIBLE);
    // the row below hasn't scrolled: the same place on screen is its last
    press(&mut h, &[Key::Down]);
    assert_eq!(
        h.focus,
        Focus::Row {
            row: 1,
            col: VISIBLE - 1
        }
    );
    press(&mut h, &[Key::Left; 2]);
    // Up from "Top rated": its window chooser at its title, then the row above, where its
    // focus was
    press(&mut h, &[Key::Up]);
    assert_eq!(h.focus, Focus::Window);
    press(&mut h, &[Key::Up]);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 8 });
}

#[test]
fn a_row_stops_at_its_ends_and_holds_fifty_at_most() {
    let mut h = Home::with_settings(tern_api::fake::FakeCore::new().settings());
    stock(
        &mut h,
        Kind::Films,
        Vec::new(),
        films(100, 80),
        Some(films(200, 80)),
    );
    assert_eq!(h.content[0].rows.len(), 2);
    assert!(h.content[0].rows.iter().all(|r| r.items.len() == ROW_TILES));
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
    assert!(matches!(h.focus, Focus::Row { row: 1, .. }));
}

#[test]
fn rows_come_and_go_with_the_library_and_the_focus_keeps_its_item() {
    let mut h = home_with(8, 0);
    press(&mut h, &[Key::Down, Key::Right, Key::Right]);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 2 });
    let on = ItemId(3);
    // something is started: it leads the row; the focus stays on its item, further along
    h.rows_answered(Kind::Films, lib::Row::Resume, Ok(started(films(50, 2), 10)));
    assert_eq!(h.content[0].rows[0].which, lib::Row::RecentlyAdded);
    assert_eq!(h.content[0].rows[0].lead, 2);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 4 });
    assert!(h.content[0].rows[0].past_lead());
    // its item moves to the front of the row: followed
    let mut recent = films(1, 8);
    recent.rotate_right(6);
    h.rows_answered(Kind::Films, lib::Row::RecentlyAdded, Ok(recent));
    let f = h.focus;
    let Focus::Row { row, col } = f else {
        panic!("{f:?}");
    };
    assert_eq!(h.content[0].rows[row].items[col].id, on);
    // what is in progress emptied while on it: the row's own first
    press(&mut h, &[Key::Back]);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 0 });
    assert!(!h.content[0].rows[0].past_lead());
    h.rows_answered(Kind::Films, lib::Row::Resume, Ok(Vec::new()));
    assert_eq!(h.focus, Focus::Row { row: 0, col: 0 });
    assert_eq!(h.content[0].rows[0].lead, 0);
    assert!(h.focus_valid(h.focus));
    // the column fits a shorter row
    h.rows_answered(Kind::Films, lib::Row::Resume, Ok(started(films(50, 1), 10)));
    press(&mut h, &[Key::Up, Key::Down]);
    assert!(h.focus_valid(h.focus));
}

#[test]
fn an_item_changed_is_updated_in_place_everywhere() {
    let mut h = home_with(4, 0);
    let mut item = films(1, 1).remove(0);
    item.state.watched = true;
    assert!(h.item_changed(&item));
    assert!(!h.item_changed(&item), "the same again: nothing");
    assert!(h.content[0].rows[0].items[0].state.watched);
    // in the full list too
    press(&mut h, &[Key::Up, Key::Select]);
    h.all_answered(
        Kind::Films,
        Sort::Title,
        Ok(lib::List {
            items: films(1, 4),
            truncated: false,
        }),
    );
    assert!(h.item_changed(&item));
    assert!(h.all.as_ref().is_some_and(|a| a.items[0].state.watched));
}

/// A removal is said as asked; the core's refusal of it, of a choice of artwork or of the
/// artwork asked for is said too, never silent.
#[test]
fn a_removal_is_said_as_asked_and_a_refusal_says_why() {
    let toast = |h: &Home| h.toast.as_ref().map(|t| t.text.clone()).unwrap_or_default();
    let mut h = home_with(10, 0);
    press(&mut h, &[Key::Down, Key::Right, Key::Select]);
    let title = h.detail.as_ref().map(|d| words::full_title(&d.item));
    let title = title.expect("a film's screen");
    press(
        &mut h,
        &[
            Key::Right,
            Key::Select,
            Key::Select,
            Key::Down,
            Key::Down,
            Key::Select,
        ],
    );
    let asked = press(&mut h, &[Key::Select]);
    let request = LibraryRequest::Remove { item: ItemId(2) };
    assert_eq!(asked, vec![Action::Library(request.clone())]);
    assert!(toast(&h).starts_with(&format!("Removing {title} from the library")));
    // refused: said, with the title
    h.library_refused(&request, LibraryError::NoLibrary, NOW);
    assert_eq!(
        toast(&h),
        format!(
            "Couldn't remove {title} from the library: the library isn't available on this box"
        )
    );
    // a choice of artwork refused
    h.toast = None;
    let set = LibraryRequest::SetArtwork {
        item: ItemId(2),
        poster: Some(lib::PictureId(7)),
        backdrop: None,
    };
    h.library_refused(&set, LibraryError::Busy, NOW);
    assert!(toast(&h).starts_with("The artwork chosen couldn't be kept: Tern is busy"));
    // the artwork asked for refused: the chooser shows why
    let mut h = home_with(10, 0);
    press(&mut h, &[Key::Down, Key::Right, Key::Select]);
    let d = h.detail.as_mut().expect("a film's screen");
    d.art = Some(crate::detail::ArtView {
        choices: crate::detail::Choices::Loading,
        row: 0,
        col: [0, 0],
    });
    h.library_refused(
        &LibraryRequest::Artwork { item: ItemId(2) },
        LibraryError::Unreachable,
        NOW,
    );
    let shown = h
        .detail
        .as_ref()
        .and_then(|d| d.art.as_ref())
        .map(|a| &a.choices);
    assert_eq!(
        shown,
        Some(&crate::detail::Choices::Failed(LibraryError::Unreachable))
    );
}

#[test]
fn ok_on_a_tile_opens_its_screen_which_plays_it_and_back_stops_and_returns() {
    let mut h = home_with(10, 0);
    press(&mut h, &[Key::Down, Key::Right]);
    let focus = h.focus;
    // OK on a film: its own screen, nothing played; Back leaves it where it was
    assert!(only_its_file(&press(&mut h, &[Key::Select])));
    assert_eq!(h.detail.as_ref().map(|d| d.item.id), Some(ItemId(2)));
    assert!(press(&mut h, &[Key::Back]).is_empty());
    assert!(h.detail.is_none());
    assert_eq!(h.focus, focus);
    // its Details, then Options: marked watched, then removed (asked twice), each asked of
    // the core
    press(&mut h, &[Key::Select, Key::Right, Key::Select, Key::Select]);
    assert_eq!(
        press(&mut h, &[Key::Select]),
        vec![Action::Library(LibraryRequest::SetWatched {
            item: ItemId(2),
            watched: true
        })]
    );
    press(&mut h, &[Key::Select, Key::Down, Key::Down, Key::Select]);
    assert_eq!(
        press(&mut h, &[Key::Select]),
        vec![Action::Library(LibraryRequest::Remove { item: ItemId(2) })]
    );
    assert!(h.detail.is_none() && h.toast.is_some());
    let mut h = home_with(10, 0);
    press(&mut h, &[Key::Down, Key::Right]);
    let focus = h.focus;
    // from its screen, Play
    press(&mut h, &[Key::Select]);
    let a = press(&mut h, &[Key::Select]);
    let (session, item) = played(&a).expect("a play");
    assert_eq!(item, ItemId(2));
    assert_eq!(
        h.playing.as_ref().map(|p| p.title.as_str()),
        Some("Film 001 (1991)")
    );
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
fn the_hero_is_one_of_the_recently_added_kept_while_it_is_there() {
    let mut h = home_with(12, 0);
    let hero = h.hero().map(|i| i.id).expect("a hero");
    assert!(h.content[0].rows[0].items.iter().any(|i| i.id == hero));
    // the row asked again: the same hero
    stock(&mut h, Kind::Films, Vec::new(), films(1, 12), None);
    assert_eq!(h.hero().map(|i| i.id), Some(hero));
    // another start picks another (here, for most seeds)
    let picks: std::collections::HashSet<ItemId> = (0..20)
        .filter_map(|seed| {
            let mut h = Home::new();
            h.set_seed(seed);
            stock(&mut h, Kind::Films, Vec::new(), films(1, 12), None);
            h.hero().map(|i| i.id)
        })
        .collect();
    assert!(picks.len() > 3, "{picks:?}");
    // gone from the library: another of them
    let rest: Vec<lib::Item> = films(1, 12).into_iter().filter(|i| i.id != hero).collect();
    stock(&mut h, Kind::Films, Vec::new(), rest, None);
    assert!(h.hero().is_some_and(|i| i.id != hero));
    // its Play plays it; Details says it waits
    let hero = h.hero().map(|i| i.id);
    let a = press(&mut h, &[Key::Select]);
    assert_eq!(played(&a).map(|p| p.1), hero);
    // Details: the hero's own screen
    let mut h = home_with(4, 0);
    let hero = h.hero().map(|i| i.id);
    let a = press(&mut h, &[Key::Right, Key::Select]);
    assert!(only_its_file(&a));
    assert_eq!(h.detail.as_ref().map(|d| d.item.id), hero);
}

/// Settings open on Media sources, the fake's sources listed (asked as the section asks),
/// the focus in its rows.
fn to_sources(h: &mut Home, fake: &mut tern_api::fake::FakeSources) {
    press(h, &[Key::Up]);
    while h.focus != Focus::Bar(Item::Settings) {
        press(h, &[Key::Right]);
    }
    press(h, &[Key::Select]);
    assert_eq!(h.overlay, Some(Overlay::Settings));
    while !h.settings.on_sources() {
        press(h, &[Key::Down]);
    }
    answer_sources(h, fake);
    press(h, &[Key::Right]);
}

/// The sources' requests a tick asks, answered by the fake.
fn answer_sources(h: &mut Home, fake: &mut tern_api::fake::FakeSources) -> usize {
    let (_, asked) = h.tick(NOW);
    let mut n = 0;
    for a in asked {
        if let Action::Sources(r) = a {
            n += 1;
            for e in fake.request(&r) {
                h.on_sources(e, NOW);
            }
        }
    }
    n
}

#[test]
fn explore_has_no_folders_and_a_source_s_browse_opens_the_browser_back_to_its_editor() {
    let mut h = home_with(4, 0);
    // the lists not answered yet (no hero): Down reaches the switch, the window chooser, and
    // nothing under it
    press(&mut h, &[Key::Up, Key::Right, Key::Right, Key::Down]);
    assert_eq!(h.focus, Focus::Explore(ExploreAt::Switch));
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Explore(ExploreAt::Window));
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Explore(ExploreAt::Window), "no Folders row");
    press(&mut h, &[Key::Back]);
    // Settings, Media sources: films' editor, then Browse (Type, Host, Path, Save, Browse)
    let mut fake = tern_api::fake::FakeSources::new();
    to_sources(&mut h, &mut fake);
    press(&mut h, &[Key::Select]);
    assert!(h.settings.sources.editor.is_some());
    let a = press(
        &mut h,
        &[Key::Down, Key::Down, Key::Down, Key::Down, Key::Select],
    );
    let root = Path::new("/storage/network/films").to_path_buf();
    assert_eq!(a, vec![Action::Browse(root.clone())]);
    assert_eq!(h.overlay, None, "the browser shows, Settings behind it");
    assert_eq!(
        h.browser.as_ref().map(|b| b.crumbs()),
        Some(vec!["Settings", "films"])
    );
    // a video in it plays by its path
    h.browser_listed(
        &root,
        Ok(Listing::new(
            vec![Entry::new(&root, OsStr::new("clip.mkv"), EntryKind::Video)],
            false,
        )),
    );
    let a = press(&mut h, &[Key::Select]);
    assert!(matches!(
        a.as_slice(),
        [Action::Playback(PlaybackRequest::Open { path, .. })] if path.ends_with("clip.mkv")
    ));
    h.playing = None;
    // Back from its first folder: the source's editor again, as it was
    press(&mut h, &[Key::Back]);
    assert!(h.browser.is_none());
    assert_eq!(h.overlay, Some(Overlay::Settings));
    assert_eq!(h.settings.sources.editor.as_ref().map(|e| e.focus), Some(4));
    press(&mut h, &[Key::Back]);
    assert!(h.settings.sources.editor.is_none());
    assert_eq!(h.overlay, Some(Overlay::Settings));
}

#[test]
fn the_sources_are_asked_every_few_seconds_while_their_section_shows_and_never_after() {
    let mut h = home_with(4, 0);
    let mut fake = tern_api::fake::FakeSources::new();
    assert_eq!(answer_sources(&mut h, &mut fake), 0, "nothing asked before");
    to_sources(&mut h, &mut fake);
    assert_eq!(h.settings.sources.sources().len(), 4);
    assert!(h.settings.sources.polling());
    // not again before the poll is due: the deadline wakes the loop for it
    assert_eq!(answer_sources(&mut h, &mut fake), 0);
    let due = h.next_deadline(NOW).expect("a deadline");
    assert_eq!(due, NOW + crate::sources::POLL);
    let (_, asked) = h.tick(due);
    assert!(matches!(
        asked.as_slice(),
        [Action::Sources(
            tern_api::sources::SourcesRequest::List { .. }
        )]
    ));
    // a state moved on the box: the next answer shows it
    fake.set_state("shows", tern_api::sources::SourceState::Mounted);
    if let [Action::Sources(r)] = asked.as_slice() {
        for e in fake.request(r) {
            h.on_sources(e, due);
        }
    }
    assert_eq!(
        h.settings.sources.sources()[1].state,
        tern_api::sources::SourceState::Mounted
    );
    // Settings left: no more asking, no deadline of the sources'
    press(&mut h, &[Key::Back, Key::Back]);
    assert_eq!(h.overlay, None);
    let (_, asked) = h.tick(due + Duration::from_secs(60));
    assert!(!asked.iter().any(|a| matches!(a, Action::Sources(_))));
    assert!(!h.settings.sources.polling());
    assert_eq!(h.settings.sources.deadline(), None);
}

#[test]
fn ok_on_movies_or_tv_opens_the_full_list_and_back_returns() {
    let mut h = home_with(4, 3);
    press(&mut h, &[Key::Up]);
    let a = press(&mut h, &[Key::Select]);
    assert_eq!(
        a,
        vec![Action::AskAll {
            kind: Kind::Films,
            sort: Sort::Title
        }]
    );
    assert_eq!(h.all_open(), Some((Kind::Films, Sort::Title)));
    h.all_answered(
        Kind::Films,
        Sort::Title,
        Ok(lib::List {
            items: films(1, 9),
            truncated: false,
        }),
    );
    // the keys are the list's: Down is its second row, OK opens the film's screen, which
    // plays
    press(&mut h, &[Key::Down]);
    assert!(only_its_file(&press(&mut h, &[Key::Select])));
    let a = press(&mut h, &[Key::Select]);
    assert_eq!(played(&a).map(|p| p.1), Some(ItemId(8)));
    h.playing = None;
    press(&mut h, &[Key::Back]);
    assert!(h.detail.is_none() && h.all.is_some());
    // another order, kept for the next opening
    let a = press(&mut h, &[Key::Up, Key::Up, Key::Right, Key::Select]);
    assert_eq!(
        a,
        vec![
            Action::AskAll {
                kind: Kind::Films,
                sort: Sort::Year
            },
            // remembered by the core: Year (1), nothing turned round
            Action::Setting(crate::settings::Ask::Set {
                key: "ui.sort.films".into(),
                value: tern_api::settings::Value::Number(1),
            }),
        ]
    );
    // OK on the order shown turns it round, and that is remembered too
    assert_eq!(
        press(&mut h, &[Key::Select]),
        vec![Action::Setting(crate::settings::Ask::Set {
            key: "ui.sort.films".into(),
            value: tern_api::settings::Value::Number(1 | 1 << 4),
        })]
    );
    // as the core gives it back at the next start
    let mut again = Home::with_settings(tern_api::fake::FakeCore::new().settings());
    let mut snap = tern_api::fake::FakeCore::new().settings();
    for s in &mut snap.settings {
        if s.key.as_str() == "ui.sort.films" {
            s.value = tern_api::settings::Value::Number(1 | 1 << 4);
        }
    }
    again.take_orders(&snap);
    assert_eq!(again.all_sort[0], Sort::Year);
    assert!(again.all_reversed[0][1] && !again.all_reversed[1][1]);
    assert_eq!(press(&mut h, &[Key::Back]), vec![Action::CloseAll]);
    assert_eq!((h.all_open(), h.focus), (None, Focus::Bar(Item::Movies)));
    // TV's opens by title, Movies' by year now
    let a = press(
        &mut h,
        &[Key::Right, Key::Select, Key::Back, Key::Left, Key::Select],
    );
    assert_eq!(
        a,
        vec![
            Action::AskAll {
                kind: Kind::Shows,
                sort: Sort::Title
            },
            Action::CloseAll,
            Action::AskAll {
                kind: Kind::Films,
                sort: Sort::Year
            }
        ]
    );
}

#[test]
fn a_failure_or_a_refusal_ends_playback_with_a_message() {
    let mut h = home_with(4, 0);
    let (session, _) = played(&press(&mut h, &[Key::Select])).expect("a play");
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

    // the library refused it (its file missing): why, and Home is back
    let mut h = home_with(4, 0);
    let (session, item) = played(&press(&mut h, &[Key::Select])).expect("a play");
    let request = LibraryRequest::Play { session, item };
    // another session's refusal is not this one's
    h.library_refused(
        &LibraryRequest::Play {
            session: SessionId(99),
            item,
        },
        LibraryError::Missing,
        NOW,
    );
    assert!(h.playing.is_some());
    h.library_refused(&request, LibraryError::Missing, NOW);
    assert!(h.playing.is_none());
    assert!(
        h.toast
            .as_ref()
            .is_some_and(|t| t.text.contains("isn't there")),
        "{:?}",
        h.toast
    );
    // another session's events are not this one's
    let mut h = home_with(4, 0);
    played(&press(&mut h, &[Key::Select])).expect("a play");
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
    let (session, _) = played(&press(&mut h, &[Key::Select])).expect("a play");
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
    assert_eq!(h.overlay, Some(Overlay::Power(PowerItem::UpdateLibrary)));
    press(&mut h, &[Key::Down]);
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
}

#[test]
fn update_library_scans_and_says_what_it_found() {
    let mut h = home_with(4, 0);
    press(
        &mut h,
        &[Key::Up, Key::Right, Key::Right, Key::Right, Key::Right],
    );
    let a = press(&mut h, &[Key::Select, Key::Select]);
    assert_eq!(a, vec![Action::Library(LibraryRequest::Scan)]);
    assert!(
        h.toast
            .as_ref()
            .is_some_and(|t| t.text.contains("Updating"))
    );
    let c = ScanCounts {
        files: 8,
        new: 2,
        ..ScanCounts::default()
    };
    h.scanning(c, Duration::ZERO);
    h.scanned(c, NOW);
    assert_eq!(
        h.toast.as_ref().map(|t| t.text.as_str()),
        Some("Library updated: 8 videos, 2 new")
    );
    // refused: why
    press(&mut h, &[Key::Select, Key::Select]);
    h.library_refused(&LibraryRequest::Scan, LibraryError::NoLibrary, NOW);
    assert!(
        h.toast
            .as_ref()
            .is_some_and(|t| t.text.contains("couldn't be updated"))
    );
    h.toast = None;
    h.scanned(c, NOW);
    assert!(h.toast.is_none(), "said once");
}

#[test]
fn a_power_request_taken_says_so_and_stops_the_keys_one_refused_says_why() {
    use tern_api::power::{PowerEvent, PowerRefusal, PowerRequest};
    let mut h = home_with(4, 0);
    let to_power = [Key::Up, Key::Right, Key::Right, Key::Right, Key::Right];
    press(&mut h, &to_power);
    // the menu, its second row, OK
    let a = press(&mut h, &[Key::Select, Key::Down, Key::Select]);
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
const TO_FROST: [Key; 7] = [
    Key::Down,
    Key::Down,
    Key::Down,
    Key::Down,
    Key::Down,
    Key::Down,
    Key::Right,
];

#[test]
fn in_settings_ok_adjusts_the_frost_and_left_and_right_step_it_in_tens() {
    let mut h = home_with(4, 0);
    assert_eq!(h.frost_percent, crate::frost::DEFAULT_PERCENT);
    assert_eq!(h.frost(), 0.3);
    // outside Settings, Left and Right move the focus, never the frost
    press(&mut h, &[Key::Up, Key::Right, Key::Right, Key::Right]);
    assert_eq!(h.frost_percent, 30);
    press(&mut h, &[Key::Select]);
    assert_eq!(h.overlay, Some(Overlay::Settings));
    press(&mut h, &TO_FROST);
    // on its row Left and Right change nothing (Right goes onto the rows' scroll bar, Left
    // back); OK starts adjusting it
    assert!(press(&mut h, &[Key::Right]).is_empty());
    assert!(h.on_bar(crate::scrollbar::ListId::SetRows));
    assert!(press(&mut h, &[Key::Left]).is_empty());
    assert_eq!((h.bar_on(), h.frost_percent), (None, 30));
    assert!(press(&mut h, &[Key::Select]).is_empty());
    assert!(h.settings.adjust);
    assert_eq!(press(&mut h, &[Key::Right]), vec![Action::Frost(40)]);
    assert_eq!(h.frost(), 0.4);
    // a held key steps on
    let held = h.key(Key::Right, true, NOW);
    assert_eq!(held, vec![Action::Frost(50)]);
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
    assert!(press(&mut h, &[Key::Right, Key::Left]).is_empty());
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

#[test]
fn the_hero_changes_every_eight_seconds_unless_it_has_the_focus() {
    let mut h = home_with(12, 0);
    let first = h.hero().map(|i| i.id);
    assert!(first.is_some());
    assert_eq!(h.focus, Focus::Hero(HeroButton::Play));
    // focused: it holds, however long
    h.tick(NOW + Duration::from_secs(60));
    assert_eq!(h.hero().map(|i| i.id), first);
    assert_eq!(h.next_deadline(NOW + Duration::from_secs(60)), None);
    // the focus on the bar: eight seconds from the last time it held
    h.key(Key::Up, false, NOW + Duration::from_secs(60));
    let at = NOW + Duration::from_secs(60) + HERO_DEFAULT;
    assert_eq!(h.next_deadline(NOW + Duration::from_secs(61)), Some(at));
    let (changed, _) = h.tick(at - Duration::from_millis(1));
    assert!(!changed);
    let (changed, _) = h.tick(at);
    assert!(changed);
    let second = h.hero().map(|i| i.id);
    assert!(second.is_some() && second != first);
    assert_eq!(h.content[0].rot.history.len(), 2);
    // never more than ten remembered; each one of Recently added
    let mut t = at;
    for _ in 0..20 {
        t += HERO_DEFAULT;
        h.tick(t);
    }
    let c = &h.content[0];
    assert_eq!(c.rot.history.len(), crate::rotation::HISTORY);
    assert_eq!(c.rot.at, crate::rotation::HISTORY - 1);
    assert!(c.rot.history.windows(2).all(|w| w[0] != w[1]));
    assert!(c.rot.history.iter().all(|id| (1..=12).contains(&id.0)));
}

#[test]
fn left_on_play_and_right_on_details_step_through_the_heroes_shown() {
    let mut h = home_with(12, 0);
    press(&mut h, &[Key::Up]);
    let mut t = NOW;
    for _ in 0..4 {
        t += HERO_DEFAULT;
        h.tick(t);
    }
    let shown = h.content[0].rot.history.clone();
    assert_eq!(shown.len(), 5);
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Hero(HeroButton::Play));
    // back two
    press(&mut h, &[Key::Left, Key::Left]);
    assert_eq!(h.hero().map(|i| i.id), Some(shown[2]));
    assert_eq!(h.focus, Focus::Hero(HeroButton::Play));
    // to Details, then forward again through the same ones
    press(&mut h, &[Key::Right]);
    assert_eq!(h.focus, Focus::Hero(HeroButton::Details));
    assert_eq!(h.hero().map(|i| i.id), Some(shown[2]));
    press(&mut h, &[Key::Right, Key::Right]);
    assert_eq!(h.hero().map(|i| i.id), Some(shown[4]));
    assert_eq!(h.content[0].rot.history, shown, "nothing new picked yet");
    // past the last: a new pick, remembered
    press(&mut h, &[Key::Right]);
    assert_eq!(h.content[0].rot.history.len(), 6);
    assert!(!shown.contains(&h.content[0].rot.history[5]));
    // to the first and no further
    press(&mut h, &[Key::Left]);
    press(&mut h, &[Key::Left; 8]);
    assert_eq!(h.hero().map(|i| i.id), Some(shown[0]));
    // held while focused
    h.tick(t + Duration::from_secs(100));
    assert_eq!(h.hero().map(|i| i.id), Some(shown[0]));
}

#[test]
fn ok_on_a_show_opens_its_episodes_and_back_closes_them() {
    use tern_api::library::fake::{FakeLibrary, SHOW};
    let lib = FakeLibrary::new();
    let mut h = home_with(3, 3);
    press(&mut h, &[Key::Up, Key::Right, Key::Select]);
    assert_eq!(h.all_open(), Some((Kind::Shows, Sort::Title)));
    h.all_answered(
        Kind::Shows,
        Sort::Title,
        Ok(lib::List {
            items: vec![lib.show()],
            truncated: false,
        }),
    );
    let a = press(&mut h, &[Key::Select]);
    assert_eq!(a, vec![Action::AskEpisodes(SHOW)]);
    assert_eq!(h.show_open(), Some(SHOW));
    let episodes: Vec<lib::Item> = lib
        .items()
        .into_iter()
        .filter(|i| i.show == Some(SHOW))
        .collect();
    let half_seen = episodes
        .iter()
        .find(|i| i.state.resume.is_some())
        .map(|i| i.id);
    let seasons = vec![lib::Season {
        number: Some(1),
        name: None,
        poster: None,
        episodes,
    }];
    let answer = crate::testing::show_answer(lib.show(), seasons);
    assert_eq!(h.episodes_answered(SHOW, answer, NOW), (true, Vec::new()));
    // the next to watch has the focus: the one half seen; OK plays it
    let a = press(&mut h, &[Key::Select]);
    assert_eq!(played(&a).map(|p| p.1), half_seen);
    h.playing = None;
    // Back: the full list again, then the bar
    assert_eq!(press(&mut h, &[Key::Back]), vec![Action::CloseEpisodes]);
    assert_eq!(h.show_open(), None);
    assert_eq!(h.all_open(), Some((Kind::Shows, Sort::Title)));
    assert_eq!(press(&mut h, &[Key::Back]), vec![Action::CloseAll]);
}

#[test]
fn the_hero_shows_the_tile_the_focus_rests_on() {
    let mut h = home_with(12, 0);
    let first = h.hero().map(|i| i.id);
    press(&mut h, &[Key::Down, Key::Right, Key::Right]);
    let Focus::Row { row, col } = h.focus else {
        panic!("the focus is on a tile");
    };
    let tile = h.content[0].rows[row].items[col].id;
    assert_ne!(Some(tile), first);
    // passing over a tile changes nothing; resting on it does
    let (changed, _) = h.tick(NOW);
    assert!(!changed);
    assert_eq!(h.hero().map(|i| i.id), first);
    assert_eq!(h.next_deadline(NOW), Some(NOW + HERO_FOLLOWS_AFTER));
    let (changed, _) = h.tick(NOW + HERO_FOLLOWS_AFTER);
    assert!(changed);
    assert_eq!(h.hero().map(|i| i.id), Some(tile));
    // it holds there, however long, and up on its buttons it is still that title
    h.tick(NOW + Duration::from_secs(60));
    assert_eq!(h.hero().map(|i| i.id), Some(tile));
    assert_eq!(h.next_deadline(NOW + Duration::from_secs(60)), None);
    press(&mut h, &[Key::Up]);
    assert_eq!(h.focus, Focus::Hero(HeroButton::Play));
    assert_eq!(h.hero().map(|i| i.id), Some(tile));
}

#[test]
fn what_is_in_progress_leads_the_recently_added_in_a_window_of_three() {
    let mut h = Home::with_settings(tern_api::fake::FakeCore::new().settings());
    stock(
        &mut h,
        Kind::Films,
        started(films(1, 5), 5),
        films(100, 20),
        None,
    );
    let row = |h: &Home| h.content[0].rows[0].clone();
    assert_eq!((row(&h).lead, row(&h).items.len()), (5, 25));
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 0 });
    // along what is in progress: the focus stays off the faded third until the last
    press(&mut h, &[Key::Right, Key::Right]);
    assert_eq!((row(&h).first, row(&h).col), (1, 2));
    press(&mut h, &[Key::Right, Key::Right]);
    assert_eq!((row(&h).first, row(&h).col), (2, 4));
    assert!(!row(&h).past_lead());
    // one more: the row's own, across the whole width
    press(&mut h, &[Key::Right]);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 5 });
    assert!(row(&h).past_lead());
    assert_eq!(row(&h).first, 5);
    // Left at its first goes back; so does Back from anywhere in it
    press(&mut h, &[Key::Left]);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 4 });
    assert!(!row(&h).past_lead());
    press(&mut h, &[Key::Right; 6]);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 10 });
    press(&mut h, &[Key::Back]);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 0 });
    assert_eq!(row(&h).first, 0);
    // Back among what is in progress: the bar, as from any row
    press(&mut h, &[Key::Back]);
    assert_eq!(h.focus, Focus::Bar(Item::Movies));
    // the hero's picks are of the recently added alone
    assert!(h.content[0].rot.history.iter().all(|id| id.0 >= 100));
}

/// The seeks among what was asked: whose, and how far.
fn sought(actions: &[Action]) -> Vec<(SessionId, i64)> {
    let seek = |a: &Action| {
        if let Action::Playback(PlaybackRequest::SeekBy { session, millis }) = a {
            Some((*session, *millis))
        } else {
            None
        }
    };
    actions.iter().filter_map(seek).collect()
}

/// The file opened last plays; its session.
fn plays(h: &mut Home, now: Duration) -> SessionId {
    let session = h.playing.as_ref().expect("a file opened").session;
    h.on_playback(PlaybackEvent::Started { session }, now);
    session
}

#[test]
fn the_steps_of_a_skip_are_the_core_s_settings_also_while_a_file_plays() {
    use tern_api::fake::FakeCore;
    use tern_api::settings::{
        ListItem, SettingKey, SettingsEvent, SettingsId, SettingsRequest, Value,
    };
    use tern_api::{CoreEvent, Request};
    let mut core = FakeCore::new();
    let mut set = |h: &mut Home, key: &str, value: Value| {
        core.send(Request::Settings(SettingsRequest::Set {
            id: SettingsId(1),
            key: SettingKey::new(key),
            value,
        }));
        for e in core.take_ready() {
            if let CoreEvent::Settings(SettingsEvent::Changed { by, settings, .. }) = e {
                h.follow_settings(settings, by);
            }
        }
    };
    let step = |item: &str, on| {
        Value::List(vec![ListItem {
            item: item.into(),
            on,
        }])
    };
    let mut h = home_with(3, 0);
    set(&mut h, "player.skip_steps", step("10", false));
    set(&mut h, "player.skip_steps", step("30", true));
    // a file opened later has them, and follows them as they change
    h.open("/media/a.mkv".into(), "a".into(), NOW);
    let first = plays(&mut h, NOW);
    let mut now = NOW + Duration::from_secs(20);
    h.tick(now);
    h.key(Key::Right, false, now);
    assert_eq!(h.next_deadline(now), Some(now));
    now += Duration::from_millis(750);
    assert_eq!(sought(&h.tick(now).1), [(first, 30_000)]);
    set(&mut h, "player.skip_steps", step("30", false));
    set(&mut h, "player.skip_steps", step("60", true));
    set(&mut h, "player.skip_delay", Value::Number(0));
    now += Duration::from_secs(5);
    assert_eq!(sought(&h.key(Key::Right, false, now)), [(first, 60_000)]);
}

#[test]
fn a_skip_that_waits_is_never_asked_of_another_session() {
    let end = Duration::from_secs(20);
    // stopped, then another file opened at once; or opened in its place
    for stop in [true, false] {
        let mut h = home_with(3, 0);
        h.open("/media/a.mkv".into(), "a".into(), NOW);
        plays(&mut h, NOW);
        let now = NOW + end;
        h.tick(now);
        h.key(Key::Right, false, now);
        if stop {
            h.key(Key::Stop, false, now);
            assert!(h.playing.is_none());
        }
        h.open("/media/b.mkv".into(), "b".into(), now);
        plays(&mut h, now);
        for n in 0..50 {
            let (_, asks) = h.tick(now + Duration::from_millis(100 * n));
            assert!(sought(&asks).is_empty(), "{stop} {n}");
        }
    }
}

#[test]
fn the_hero_s_time_is_the_core_s_setting_and_follows_its_changes() {
    use tern_api::fake::FakeCore;
    use tern_api::settings::{SettingKey, SettingsEvent, SettingsId, SettingsRequest, Value};
    use tern_api::{CoreEvent, Request};
    let mut core = FakeCore::new();
    let mut h = home_with(12, 0);
    assert_eq!(h.hero_every(), HERO_DEFAULT);
    assert_eq!(HERO_DEFAULT, Duration::from_secs(8));
    let mut set = |h: &mut Home, id: u64, secs: i64| {
        core.send(Request::Settings(SettingsRequest::Set {
            id: SettingsId(id),
            key: SettingKey::new(crate::frost::HERO_KEY),
            value: Value::Number(secs),
        }));
        for e in core.take_ready() {
            if let CoreEvent::Settings(SettingsEvent::Changed { by, settings, .. }) = e {
                h.follow_settings(settings, by);
            }
        }
    };
    // held while focused; from the bar it counts from the last time it held
    h.tick(NOW);
    press(&mut h, &[Key::Up]);
    set(&mut h, 1, 15);
    assert_eq!(h.hero_every(), Duration::from_secs(15));
    let first = h.hero().map(|i| i.id);
    assert_eq!(
        h.next_deadline(NOW + Duration::from_secs(1)),
        Some(NOW + Duration::from_secs(15))
    );
    let (changed, _) = h.tick(NOW + HERO_DEFAULT);
    assert!(!changed, "not at the old eight seconds");
    assert_eq!(h.hero().map(|i| i.id), first);
    let (changed, _) = h.tick(NOW + Duration::from_secs(15));
    assert!(changed);
    assert_ne!(h.hero().map(|i| i.id), first);
    // shorter: the next one sooner
    set(&mut h, 2, 4);
    assert_eq!(
        h.next_deadline(NOW + Duration::from_secs(16)),
        Some(NOW + Duration::from_secs(19))
    );
}

#[test]
fn a_digit_key_types_on_settings_keyboard_and_its_last_character_hides_in_time() {
    let mut h = home_with(4, 0);
    press(
        &mut h,
        &[Key::Up, Key::Right, Key::Right, Key::Right, Key::Select],
    );
    assert_eq!(h.overlay, Some(Overlay::Settings));
    let key = "library.tmdb_key";
    let live = h.frost_now();
    let place = crate::settings::words::place(key).0;
    h.settings.section = h
        .settings
        .sections()
        .iter()
        .position(|s| s.name == place)
        .expect("its section");
    h.settings.pane = crate::settings::Pane::Rows;
    h.settings.row = h
        .settings
        .rows(live)
        .iter()
        .position(|r| r.id == crate::settings::RowId::Setting(key.to_string()))
        .expect("its row");
    assert!(press(&mut h, &[Key::Select]).is_empty());
    assert!(h.settings.keyboard.is_some());
    let seven = Key::number(7).expect("a digit");
    assert!(press(&mut h, &[seven]).is_empty());
    let kb = &h.settings.keyboard.as_ref().expect("open").kb;
    assert_eq!((kb.text().as_str(), kb.shown().as_str()), ("7", "7"));
    let hide = NOW + crate::keyboard::REVEAL;
    assert!(h.next_deadline(NOW).is_some_and(|d| d <= hide));
    let (changed, _) = h.tick(hide);
    assert!(changed);
    let kb = &h.settings.keyboard.as_ref().expect("open").kb;
    assert_eq!(kb.shown(), crate::keyboard::DOT.to_string());
    // Back leaves the keyboard, then the rows, then Settings
    press(&mut h, &[Key::Back]);
    assert!(h.settings.keyboard.is_none());
    assert_eq!(h.overlay, Some(Overlay::Settings));
    press(&mut h, &[Key::Back, Key::Back]);
    assert_eq!(h.overlay, None);
}

/// The show's options, through the fake core: what each sends, and the view following the
/// core's answers.
#[test]
fn a_shows_options_send_the_core_its_requests() {
    use tern_api::CoreEvent;
    use tern_api::fake::FakeCore;
    use tern_api::library::LibraryEvent;
    use tern_api::library::fake::{SHOW, show_item};
    let mut core = FakeCore::new();
    let mut h = home_with(3, 3);
    // a show opened from the TV's full list; the fake core answers its episodes
    press(&mut h, &[Key::Up, Key::Right, Key::Select]);
    let show = core.library().show();
    h.all_answered(
        Kind::Shows,
        Sort::Title,
        Ok(lib::List {
            items: vec![show],
            truncated: false,
        }),
    );
    let mut sent = |h: &mut Home, actions: Vec<Action>| -> Vec<LibraryRequest> {
        let mut asked = Vec::new();
        for a in actions {
            let r = match a.clone() {
                Action::AskEpisodes(s) => LibraryRequest::Episodes {
                    id: lib::QueryId(1),
                    show: s,
                },
                Action::Library(r) => {
                    asked.push(r.clone());
                    r
                }
                // the show's state on Sonarr: not this test's
                Action::CloseEpisodes | Action::ArrTitleState(..) => continue,
                Action::Playback(_)
                | Action::Subtitles(_)
                | Action::Power(_)
                | Action::AskAll { .. }
                | Action::CloseAll
                | Action::AskExplore(_)
                | Action::AskTop(..)
                | Action::AskFileInfo(_)
                | Action::AskExploreDetails(..)
                | Action::AskItem(_)
                | Action::Search(_)
                | Action::Frost(_)
                | Action::Setting(_)
                | Action::Browse(_)
                | Action::Sources(_)
                | Action::RequestTitle(..)
                | Action::RequestSeasons(..)
                | Action::ArrStatus
                | Action::ArrChoices(_)
                | Action::Hook(..)
                | Action::Setup(_)
                | Action::Backup(_) => panic!("not asked here: {a:?}"),
            };
            core.send(tern_api::Request::Library(r));
            // the fake answers artwork for an episode's or a film's item only: the show's
            // is answered below, as the core does
            for e in core.take_ready() {
                if let CoreEvent::Library(LibraryEvent::Episodes { show, episodes, .. }) = e {
                    h.episodes_answered(show, episodes, NOW);
                } else if let CoreEvent::Library(
                    LibraryEvent::Item { item } | LibraryEvent::ItemChanged { item },
                ) = e
                {
                    h.item_changed(&item);
                }
            }
        }
        asked
    };
    let a = press(&mut h, &[Key::Select]);
    sent(&mut h, a);
    let eps: Vec<ItemId> = h
        .show
        .as_ref()
        .map(|v| v.episodes().iter().map(|i| i.id).collect())
        .unwrap_or_default();
    assert_eq!(eps.len(), 3);
    let on = |h: &Home| h.show.as_ref().map(|v| (v.season, v.focus));
    let at = on(&h);
    // Right on an episode: its options, the season unchanged; mark it watched
    let a = press(&mut h, &[Key::Right]);
    assert!(a.is_empty());
    assert_eq!(on(&h), at);
    let focused = eps[at.map_or(0, |a| a.1)];
    let a = press(&mut h, &[Key::Select]);
    assert_eq!(
        sent(&mut h, a),
        [LibraryRequest::SetWatched {
            item: focused,
            watched: true
        }]
    );
    let watched = |h: &Home, id: ItemId| {
        h.show
            .as_ref()
            .is_some_and(|v| v.episodes().iter().any(|i| i.id == id && i.state.watched))
    };
    assert!(watched(&h, focused), "the core's answer shows");
    // Up to the bar, Up: the season's options; the season marked in one request
    press(&mut h, &[Key::Up, Key::Up, Key::Up]);
    assert!(h.show.as_ref().is_some_and(|v| v.chooser));
    let season = h
        .show
        .as_ref()
        .and_then(|v| v.seasons.get(v.season))
        .map(|s| s.number);
    let a = press(&mut h, &[Key::Up, Key::Select]);
    assert_eq!(
        sent(&mut h, a),
        [LibraryRequest::SetSeasonWatched {
            show: SHOW,
            season: season.flatten(),
            watched: true
        }]
    );
    assert!(eps.iter().all(|&id| watched(&h, id)));
    // Left off the first season: the bubble; the series unmarked through the show's item
    let a = press(&mut h, &[Key::Left, Key::Select, Key::Select]);
    assert_eq!(
        sent(&mut h, a),
        [LibraryRequest::SetWatched {
            item: show_item(),
            watched: false
        }]
    );
    assert!(eps.iter().all(|&id| !watched(&h, id)));
    // its artwork, then a poster chosen
    let a = press(&mut h, &[Key::Select, Key::Down, Key::Select]);
    assert_eq!(
        sent(&mut h, a),
        [LibraryRequest::Artwork { item: show_item() }]
    );
    let pick = |p| lib::ArtworkChoice {
        picture: lib::PictureId(p),
        preview: lib::PictureId(p),
    };
    assert!(h.artwork_answered(
        show_item(),
        Ok(lib::ArtworkChoices {
            posters: vec![pick(11)],
            backdrops: vec![pick(12)],
        })
    ));
    let a = press(&mut h, &[Key::Select]);
    assert!(matches!(
        sent(&mut h, a).as_slice(),
        [LibraryRequest::SetArtwork { item, poster: Some(_), backdrop: None }] if *item == show_item()
    ));
    press(&mut h, &[Key::Back]);
    // an episode removed from the season's: its request alone
    let a = press(&mut h, &[Key::Down, Key::Left, Key::Down, Key::Down]);
    assert!(a.is_empty());
    let a = press(&mut h, &[Key::Select, Key::Select]);
    assert_eq!(sent(&mut h, a), [LibraryRequest::Remove { item: eps[0] }]);
    assert_eq!(h.show_open(), Some(SHOW));
    // the series removed: the show's item, and the view closes
    let a = press(
        &mut h,
        &[Key::Up, Key::Left, Key::Select, Key::Down, Key::Down],
    );
    assert!(a.is_empty());
    let a = press(&mut h, &[Key::Select, Key::Select]);
    assert_eq!(
        a,
        [
            Action::Library(LibraryRequest::Remove { item: show_item() }),
            Action::CloseEpisodes
        ]
    );
    assert_eq!(h.show_open(), None);
    assert_eq!(h.all_open(), Some((Kind::Shows, Sort::Title)));
}

#[test]
fn reset_artwork_is_asked_by_ok_twice_and_its_answer_or_refusal_is_said() {
    use crate::settings::{RESET_LABEL, RowId};
    let mut h = home_with(4, 0);
    press(&mut h, &[Key::Up]);
    while h.focus != Focus::Bar(Item::Settings) {
        press(&mut h, &[Key::Right]);
    }
    press(&mut h, &[Key::Select]);
    assert_eq!(h.overlay, Some(Overlay::Settings));
    let media = h
        .settings
        .sections()
        .iter()
        .position(|s| s.name == "Media")
        .expect("Media");
    while h.settings.section < media {
        press(&mut h, &[Key::Down]);
    }
    press(&mut h, &[Key::Right]);
    let live = h.frost_now();
    for _ in 0..100 {
        let rows = h.settings.rows(live);
        if rows.get(h.settings.row).map(|r| &r.id) == Some(&RowId::ResetArtwork) {
            break;
        }
        press(&mut h, &[Key::Down]);
    }
    assert!(
        press(&mut h, &[Key::Select]).is_empty(),
        "OK once asks nothing"
    );
    assert_eq!(
        press(&mut h, &[Key::Select]),
        vec![Action::Library(LibraryRequest::ResetArtwork)]
    );
    assert!(
        press(&mut h, &[Key::Select]).is_empty(),
        "once, while it runs"
    );
    // refused: said under the rows
    h.library_refused(&LibraryRequest::ResetArtwork, LibraryError::Busy, NOW);
    let rows = h.settings.rows(live);
    assert_eq!(
        h.settings.note(&rows),
        "The artwork couldn't be reset: Tern is busy, try again in a moment"
    );
    // answered: said for a moment, the row as before; what a screen shows asked again
    press(&mut h, &[Key::Select, Key::Select]);
    let a = h.artwork_reset(3, NOW);
    assert!(
        a.is_empty(),
        "no screen open: the rows come with RowChanged"
    );
    assert_eq!(
        h.toast.as_ref().map(|t| t.text.as_str()),
        Some("Artwork reset: 3 titles")
    );
    let rows = h.settings.rows(live);
    assert_eq!(
        rows.get(h.settings.row).map(|r| r.label.as_str()),
        Some(RESET_LABEL)
    );
    let film = h.content[0].rows[0].items[0].clone();
    h.detail = Some(crate::detail::DetailView::open(film.clone()));
    assert_eq!(h.artwork_reset(1, NOW), vec![Action::AskItem(film.id)]);
}

#[test]
fn the_database_s_check_and_repair_are_asked_kept_while_settings_is_open_and_their_end_is_said() {
    use crate::settings::RowId;
    use crate::store::{CHECK, CHECKING, REPAIR};
    use tern_api::library::{StoreHealth, StoreRepair};
    let damaged = StoreHealth::Damaged { marks: true };
    let mut h = home_with(4, 0);
    // into Settings, onto the row (from anywhere on Home)
    let to_row = |h: &mut Home| {
        if h.focus != Focus::Bar(Item::Settings) {
            press(h, &[Key::Up]);
        }
        while h.focus != Focus::Bar(Item::Settings) {
            press(h, &[Key::Right]);
        }
        press(h, &[Key::Select]);
        assert_eq!(h.overlay, Some(Overlay::Settings));
        let media = h
            .settings
            .sections()
            .iter()
            .position(|s| s.name == "Media")
            .expect("Media");
        while h.settings.section < media {
            press(h, &[Key::Down]);
        }
        press(h, &[Key::Right]);
        let live = h.frost_now();
        for _ in 0..100 {
            if h.settings.rows(live).get(h.settings.row).map(|r| &r.id) == Some(&RowId::Store) {
                return;
            }
            press(h, &[Key::Down]);
        }
        panic!("no row for the database");
    };
    let row = |h: &Home| {
        let rows = h.settings.rows(h.frost_now());
        let label = rows.get(h.settings.row).map(|r| r.label.clone());
        (label.unwrap_or_default(), h.settings.note(&rows))
    };
    to_row(&mut h);
    let check = vec![Action::Library(LibraryRequest::CheckStore)];
    assert_eq!(press(&mut h, &[Key::Select]), check, "at once");
    assert!(press(&mut h, &[Key::Select]).is_empty(), "once");
    h.library_refused(&LibraryRequest::CheckStore, LibraryError::Busy, NOW);
    assert_eq!(
        row(&h),
        (
            CHECK.to_string(),
            "The database couldn't be checked: something is playing or Tern is busy, try again \
             in a moment"
                .to_string()
        )
    );
    assert!(h.toast.is_none(), "said under the rows");
    // Settings left while it runs: the answer is there as it opens again
    assert_eq!(press(&mut h, &[Key::Select]), check);
    press(&mut h, &[Key::Back, Key::Back]);
    assert_eq!(h.overlay, None);
    to_row(&mut h);
    assert_eq!(row(&h).0, CHECKING);
    press(&mut h, &[Key::Back, Key::Back]);
    h.settings.store.checked(damaged);
    to_row(&mut h);
    assert_eq!(row(&h).0, REPAIR);
    // seen, and Settings closed: forgotten
    press(&mut h, &[Key::Back, Key::Back]);
    to_row(&mut h);
    assert_eq!(row(&h).0, CHECK);
    // another section and back: kept
    press(&mut h, &[Key::Select]);
    h.settings.store.checked(damaged);
    press(&mut h, &[Key::Back, Key::Up, Key::Down, Key::Right]);
    assert!(
        h.settings
            .rows(h.frost_now())
            .iter()
            .any(|r| r.label == REPAIR)
    );
    press(&mut h, &[Key::Back, Key::Back]);
    to_row(&mut h);
    press(&mut h, &[Key::Select]);
    h.settings.store.checked(damaged);
    assert!(press(&mut h, &[Key::Select]).is_empty(), "OK once");
    assert_eq!(
        press(&mut h, &[Key::Select]),
        vec![Action::Library(LibraryRequest::RepairStore)]
    );
    h.library_refused(&LibraryRequest::RepairStore, LibraryError::Backlog, NOW);
    assert_eq!(
        row(&h),
        (
            REPAIR.to_string(),
            "The database couldn't be repaired: Tern is busy, try again in a moment".to_string()
        )
    );
    // the program started next, on a fresh Home: said there, longer than a common message
    let mut h = home_with(4, 0);
    let toast = |h: &Home| h.toast.as_ref().map(|t| t.text.clone());
    h.store_repaired(Some(StoreRepair::default()), NOW);
    assert_eq!(h.overlay, None);
    assert_eq!(toast(&h).as_deref(), Some("Library database repaired"));
    h.tick(NOW + TOAST_FOR);
    assert!(h.toast.is_some());
    h.tick(NOW + REPAIRED_FOR);
    assert!(h.toast.is_none());
    h.store_repaired(None, NOW);
    assert_eq!(
        toast(&h).as_deref(),
        Some("The library database couldn't be repaired. Nothing was changed.")
    );
}

#[test]
fn a_shows_item_played_names_the_episode_the_core_chose() {
    use tern_api::fake::FakeCore;
    use tern_api::library::Title;
    use tern_api::{CoreEvent, Request};
    let mut h = home_with(4, 0);
    // the show's item, as the lists give it: its logo, no episode line
    let mut show = films(1, 1).remove(0);
    show.id = tern_api::library::fake::show_item();
    show.title = Title::Show {
        name: "A made-up show".to_string(),
        episodes: 3,
        seasons: 1,
    };
    let asked = h.play_item(&show, NOW);
    let session = h.playing.as_ref().map(|p| p.session).expect("a session");
    assert_eq!(
        h.playing.as_ref().and_then(|p| p.heading.line.clone()),
        None
    );
    // the fake core plays its next episode and says which
    let mut core = FakeCore::new();
    for a in asked {
        if let Action::Library(r) = a {
            core.send(Request::Library(r));
        }
    }
    let mut library = crate::library::Library::default();
    let mut said = None;
    for e in core.take_ready() {
        if let CoreEvent::Library(e) = e {
            for u in library.on_event(e, NOW) {
                if let crate::library::Update::Playing { session: s, item } = u {
                    said = Some(h.library_playing(s, &item));
                    // another session's: nothing
                    let other = SessionId(session.0 + 1);
                    assert_eq!(h.library_playing(other, &item), (false, Vec::new()));
                    // the item known already keeps its heading
                    assert_eq!(h.library_playing(s, &item), (false, Vec::new()));
                }
            }
        }
    }
    let (changed, _) = said.expect("the episode said");
    assert!(changed);
    let heading = &h.playing.as_ref().expect("playing").heading;
    assert_ne!(heading.item, Some(show.id));
    assert!(
        heading
            .line
            .as_deref()
            .is_some_and(|l| l.starts_with("S01E02")),
        "{heading:?}"
    );
    assert_eq!(heading.name, "Harbour Lights", "the series' name");
}

/// Episode `n` of season 1 of the made-up show `show`, its id `id`.
fn episode(id: u64, show: u64, n: u16) -> lib::Item {
    let mut i = films(id, 1).remove(0);
    i.title = lib::Title::Episode {
        show: format!("Show {show}"),
        season: Some(1),
        episodes: vec![n],
        hint: None,
        aired: None,
    };
    i.show = Some(lib::ShowId(show));
    i
}

/// The item a key played, whatever else it asked.
fn played_item(actions: &[Action]) -> Option<ItemId> {
    actions.iter().find_map(|a| {
        if let Action::Library(LibraryRequest::Play { item, .. }) = a {
            Some(*item)
        } else {
            None
        }
    })
}

/// Home on TV, its one recently added `newest` (the hero), the core's Continue `next`.
fn tv_hero(next: Vec<lib::Item>, newest: lib::Item) -> Home {
    let mut h = home_with(0, 0);
    stock(&mut h, Kind::Shows, next, vec![newest], None);
    h.tab = Tab::Tv;
    h.focus = Focus::Hero(HeroButton::Play);
    h
}

#[test]
fn the_hero_s_play_says_resume_for_a_film_in_progress_and_plays_it() {
    let mut h = home_with(0, 0);
    stock(
        &mut h,
        Kind::Films,
        Vec::new(),
        started(films(1, 1), 20),
        None,
    );
    h.focus = Focus::Hero(HeroButton::Play);
    assert_eq!(
        h.hero_play().map(|(w, i)| (w, i.id)),
        Some((RESUME, ItemId(1)))
    );
    assert_eq!(played_item(&press(&mut h, &[Key::Select])), Some(ItemId(1)));
    // not started: Play
    let mut h = home_with(1, 0);
    h.focus = Focus::Hero(HeroButton::Play);
    assert_eq!(h.hero_play().map(|(w, _)| w), Some(PLAY));
}

/// OK on a film in progress, in Continue, brings its hero down with Resume lit (the user,
/// 2026-12-30); the Play key on its tile resumes it at once.
#[test]
fn ok_on_a_film_in_progress_brings_its_hero_down_and_play_resumes_it() {
    let movies = || {
        let mut h = Home::new();
        let mut recent = films(1, 10);
        recent[4] = started(films(5, 1), 40).remove(0);
        stock(&mut h, Kind::Films, vec![recent[4].clone()], recent, None);
        h
    };
    // in Continue alone, not among the recently added too
    assert_eq!(
        row_of(&movies(), 0),
        (vec![5], vec![1, 2, 3, 4, 6, 7, 8, 9, 10])
    );
    let at = Focus::Row { row: 0, col: 0 };
    for followed in [true, false] {
        let mut h = movies();
        h.focus = at;
        if followed {
            h.tick(NOW);
            h.tick(NOW + HERO_FOLLOWS_AFTER);
        } else {
            // the hero still another's
            h.content[0].hero = Some(ItemId(1));
        }
        assert!(only_its_file(&press(&mut h, &[Key::Select])), "{at:?}");
        assert!(h.playing.is_none());
        let d = h.detail.as_ref().expect("the film's hero");
        assert_eq!((d.item.id, d.open), (ItemId(5), false));
        assert_eq!(d.slides, followed, "{at:?}");
        assert_eq!(h.play_of(&d.item).0, RESUME);
        assert_eq!(h.lit_button(), Some(HeroButton::Play));
        // Back: the tile it was opened from
        assert!(press(&mut h, &[Key::Back]).is_empty());
        assert!(h.detail.is_none());
        assert_eq!(h.focus, at);
        // OK twice resumes it
        let out = press(&mut h, &[Key::Select, Key::Select]);
        assert_eq!(played_item(&out), Some(ItemId(5)));
    }
    let mut h = movies();
    h.focus = at;
    assert_eq!(played_item(&press(&mut h, &[Key::Play])), Some(ItemId(5)));
    assert!(h.detail.is_none());
}

#[test]
fn a_series_with_an_episode_in_progress_resumes_that_episode() {
    // the newest is episode 5; the core's Continue says episode 2 stopped part way
    let mut mid = episode(502, 7, 2);
    mid.state.resume = Some(Duration::from_secs(600));
    let mut h = tv_hero(vec![mid], episode(505, 7, 5));
    // in progress, so its item is Continue's; it is all there is, so the hero is it
    assert_eq!(h.hero().map(|i| i.id), Some(ItemId(502)));
    assert_eq!(
        h.hero_play().map(|(w, i)| (w, i.id)),
        Some((RESUME, ItemId(502)))
    );
    assert_eq!(
        played_item(&press(&mut h, &[Key::Select])),
        Some(ItemId(502))
    );
}

#[test]
fn a_series_part_watched_continues_with_the_next_episode() {
    // episode 3 is the one after the one watched last, not started
    let mut h = tv_hero(vec![episode(503, 7, 3)], episode(505, 7, 5));
    assert_eq!(
        h.hero_play().map(|(w, i)| (w, i.id)),
        Some((CONTINUE, ItemId(503)))
    );
    assert_eq!(
        played_item(&press(&mut h, &[Key::Select])),
        Some(ItemId(503))
    );
    // Play from Details plays the same
    let mut h = tv_hero(vec![episode(503, 7, 3)], episode(505, 7, 5));
    h.focus = Focus::Hero(HeroButton::Details);
    let out: Vec<Action> = h.key(Key::Play, false, NOW);
    assert_eq!(played_item(&out), Some(ItemId(503)));
}

/// The tiles of shelf `k`'s joined row, what is in progress and the recently added, by their
/// ids.
fn row_of(h: &Home, k: usize) -> (Vec<u64>, Vec<u64>) {
    let r = &h.content[k].rows[0];
    let ids = |i: &[lib::Item]| i.iter().map(|i| i.id.0).collect();
    (ids(&r.items[..r.lead]), ids(&r.items[r.lead..]))
}

fn tv_row(h: &Home) -> (Vec<u64>, Vec<u64>) {
    row_of(h, 1)
}

/// A title in progress shows in Continue alone, whichever row is answered first, and is back
/// among the recently added once Continue lets it go: a series, and a film.
#[test]
fn a_title_in_progress_isnt_among_the_recently_added_too() {
    let recent = || vec![episode(505, 7, 5), episode(601, 8, 1), episode(702, 9, 2)];
    let mut h = home_with(0, 0);
    stock(
        &mut h,
        Kind::Shows,
        vec![episode(602, 8, 2)],
        recent(),
        None,
    );
    assert_eq!(tv_row(&h), (vec![602], vec![505, 702]));
    // the recently added first, then Continue
    let mut h = home_with(0, 0);
    h.rows_answered(Kind::Shows, lib::Row::RecentlyAdded, Ok(recent()));
    assert_eq!(tv_row(&h), (vec![], vec![505, 601, 702]));
    let on = |h: &mut Home, next| h.rows_answered(Kind::Shows, lib::Row::Continue, Ok(next));
    on(&mut h, vec![episode(602, 8, 2), episode(703, 9, 3)]);
    assert_eq!(tv_row(&h), (vec![602, 703], vec![505]));
    // every one of them begun: Continue alone, and the hero one of them
    on(
        &mut h,
        vec![episode(505, 7, 5), episode(602, 8, 2), episode(703, 9, 3)],
    );
    assert_eq!(tv_row(&h), (vec![505, 602, 703], vec![]));
    h.tab = Tab::Tv;
    assert!(h.hero().is_some());
    // watched to its end, nothing to come
    on(&mut h, vec![episode(602, 8, 2)]);
    assert_eq!(tv_row(&h), (vec![602], vec![505, 702]));
    // a film the same (the user, 2026-12-31), whichever answer comes first
    let mut h = home_with(0, 0);
    h.rows_answered(Kind::Films, lib::Row::RecentlyAdded, Ok(films(1, 5)));
    assert_eq!(row_of(&h, 0), (vec![], vec![1, 2, 3, 4, 5]));
    let on = |h: &mut Home, begun| h.rows_answered(Kind::Films, lib::Row::Resume, Ok(begun));
    on(&mut h, films(3, 1));
    assert_eq!(row_of(&h, 0), (vec![3], vec![1, 2, 4, 5]));
    // every one of them begun: Continue alone, and the hero one of them
    on(&mut h, films(1, 5));
    assert_eq!(row_of(&h, 0), (vec![1, 2, 3, 4, 5], vec![]));
    assert!(h.hero().is_some());
    // watched to its end, or its place cleared: back in its place
    on(&mut h, films(5, 1));
    assert_eq!(row_of(&h, 0), (vec![5], vec![1, 2, 3, 4]));
    on(&mut h, Vec::new());
    assert_eq!(row_of(&h, 0), (vec![], vec![1, 2, 3, 4, 5]));
    // of two versions, another of them in each row: still the one film
    let extended = two_versions();
    let mut plain = extended.clone();
    plain.id = extended.versions()[0].item;
    assert_ne!(plain.id, extended.id);
    for (begun, recent) in [(&extended, &plain), (&plain, &extended)] {
        let mut h = home_with(0, 0);
        let all = vec![films(1, 1).remove(0), recent.clone()];
        stock(&mut h, Kind::Films, vec![begun.clone()], all, None);
        assert_eq!(row_of(&h, 0), (vec![begun.id.0], vec![1]));
    }
    // a film of a collection: Continue has the film itself, the card stays for its others
    let mut core = fake_core();
    let loft = tern_api::library::fake::loft_item();
    let entry = core.library().item(loft).expect("the collection");
    let member = entry.collection().expect("one").members[0].clone();
    let mut h = fake_home(&mut core);
    on(&mut h, vec![member.clone()]);
    let (begun, own) = row_of(&h, 0);
    assert_eq!(begun, [member.id.0]);
    assert!(own.contains(&loft.0) && !own.contains(&member.id.0));
}

/// A film played from the recently added goes to Continue as a series does: the hero and the
/// focus go with it, by whichever of its versions the core then gives.
#[test]
fn a_film_begun_takes_the_hero_and_the_focus_with_it_to_continue() {
    let extended = two_versions();
    let mut plain = extended.clone();
    plain.id = extended.versions()[0].item;
    for (played, begun) in [
        (films(3, 1).remove(0), films(3, 1).remove(0)),
        (plain, extended),
    ] {
        let mut recent = films(1, 5);
        recent[2] = played.clone();
        let mut h = home_with(0, 0);
        stock(&mut h, Kind::Films, films(90, 1), recent, None);
        h.focus = Focus::Row { row: 0, col: 3 };
        h.content[0].rows[0].col = 3;
        h.content[0].hero = Some(played.id);
        let next = vec![begun.clone(), films(90, 1).remove(0)];
        h.rows_answered(Kind::Films, lib::Row::Resume, Ok(next));
        assert_eq!(row_of(&h, 0), (vec![begun.id.0, 90], vec![1, 2, 4, 5]));
        assert_eq!(h.focus, Focus::Row { row: 0, col: 0 });
        assert_eq!(h.content[0].rows[0].col, 0);
        assert_eq!(h.hero().map(|i| i.id), Some(begun.id));
    }
    // watched to its end: back in its place among the recently added, the row scrolled there
    let mut h = home_with(0, 0);
    stock(&mut h, Kind::Films, films(20, 1), films(1, 30), None);
    h.focus = Focus::Row { row: 0, col: 0 };
    h.content[0].hero = Some(ItemId(20));
    h.rows_answered(Kind::Films, lib::Row::Resume, Ok(Vec::new()));
    let r = &h.content[0].rows[0];
    assert_eq!((h.focus, r.col), (Focus::Row { row: 0, col: 19 }, 19));
    assert!((r.first..r.first + VISIBLE).contains(&19), "{}", r.first);
    assert_eq!(h.hero().map(|i| i.id), Some(ItemId(20)));
}

/// A series played from the recently added goes to Continue: the hero and the focus go with
/// it, not on to its neighbour.
#[test]
fn a_series_begun_takes_the_hero_and_the_focus_with_it_to_continue() {
    let recent = || vec![episode(505, 7, 5), episode(601, 8, 1), episode(702, 9, 2)];
    let mut h = home_with(0, 0);
    stock(
        &mut h,
        Kind::Shows,
        vec![episode(801, 10, 1)],
        recent(),
        None,
    );
    h.tab = Tab::Tv;
    h.focus = Focus::Row { row: 0, col: 2 };
    h.content[1].rows[0].col = 2;
    h.content[1].hero = Some(ItemId(601));
    let next = vec![episode(602, 8, 2), episode(801, 10, 1)];
    h.rows_answered(Kind::Shows, lib::Row::Continue, Ok(next));
    assert_eq!(tv_row(&h), (vec![602, 801], vec![505, 702]));
    assert_eq!(h.focus, Focus::Row { row: 0, col: 0 });
    assert_eq!(h.content[1].rows[0].col, 0);
    assert_eq!(h.hero().map(|i| i.id), Some(ItemId(602)));
    // the one after it, once that is watched: still the series'
    let next = vec![episode(801, 10, 1), episode(603, 8, 3)];
    h.rows_answered(Kind::Shows, lib::Row::Continue, Ok(next));
    assert_eq!(h.focus, Focus::Row { row: 0, col: 1 });
    assert_eq!(h.hero().map(|i| i.id), Some(ItemId(603)));
}

#[test]
fn a_series_not_played_says_play_and_plays_its_show_s_next_episode() {
    // the core's Continue has another show only
    let mut h = tv_hero(vec![episode(900, 8, 1)], episode(505, 7, 5));
    assert_eq!(
        h.hero_play().map(|(w, i)| (w, i.id)),
        Some((PLAY, ItemId(505)))
    );
    // not the hero's own item, its newest episode: the show's, for the core to choose
    let show = lib::ShowId(7);
    let asked = press(&mut h, &[Key::Select]);
    assert_eq!(asked, [Action::AskEpisodes(show)]);
    let (own, seasons) = crate::testing::show_with(700, 7, 5, 0);
    let answer = crate::testing::show_answer(own, seasons);
    let (_, out) = h.episodes_answered(show, answer, NOW);
    assert_eq!(played_item(&out), Some(ItemId(700)));
    // the word follows the core's state: played, Continue comes with the next one
    h.playing = None;
    h.rows_answered(
        Kind::Shows,
        lib::Row::Continue,
        Ok(vec![episode(506, 7, 6)]),
    );
    assert_eq!(
        h.hero_play().map(|(w, i)| (w, i.id)),
        Some((CONTINUE, ItemId(506)))
    );
}

#[test]
fn top_rated_s_window_is_chosen_at_its_title_and_kept_for_the_session() {
    use lib::Window;
    let mut h = Home::with_settings(tern_api::fake::FakeCore::new().settings());
    stock(
        &mut h,
        Kind::Films,
        Vec::new(),
        films(100, 12),
        Some(films(200, 12)),
    );
    let top = lib::Row::TopRated(Window::Year);
    assert_eq!(h.content[0].rows[1].which, top);
    assert_eq!(h.content[0].rows[1].title, "Top rated");
    // Down to the first row, Down to Top rated, Up to its chooser
    press(&mut h, &[Key::Down, Key::Down, Key::Right, Key::Up]);
    assert_eq!(h.focus, Focus::Window);
    // Right: the next window, its row asked; Right past the last does nothing
    assert_eq!(
        press(&mut h, &[Key::Right]),
        vec![Action::AskTop(Kind::Films, Window::AllTime)]
    );
    assert!(press(&mut h, &[Key::Right]).is_empty());
    assert_eq!(h.top[0], Window::AllTime);
    // what the row showed stays, from its start, until the answer comes
    assert_eq!(h.content[0].rows[1].items.len(), 12);
    assert_eq!(h.content[0].rows[1].first, 0);
    // a late answer of the window left is dropped
    assert!(!h.rows_answered(Kind::Films, top, Ok(films(300, 3))));
    assert!(h.rows_answered(
        Kind::Films,
        lib::Row::TopRated(Window::AllTime),
        Ok(films(400, 30))
    ));
    assert_eq!(h.content[0].rows[1].items[0].id, ItemId(400));
    // Down to its titles, Up to the chooser, Up to the row above, Back to the bar
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Row { row: 1, col: 0 });
    press(&mut h, &[Key::Up, Key::Up]);
    assert!(matches!(h.focus, Focus::Row { row: 0, .. }));
    // a window with nothing rated: the row stays, the focus on its chooser
    press(&mut h, &[Key::Down, Key::Up]);
    assert_eq!(h.focus, Focus::Window);
    assert_eq!(
        press(&mut h, &[Key::Left, Key::Left, Key::Left]),
        vec![
            Action::AskTop(Kind::Films, Window::Year),
            Action::AskTop(Kind::Films, Window::Month),
            Action::AskTop(Kind::Films, Window::Week),
        ]
    );
    h.key(Key::Down, false, NOW);
    assert!(h.rows_answered(
        Kind::Films,
        lib::Row::TopRated(Window::Week),
        Ok(Vec::new())
    ));
    assert!(h.content[0].rows[1].items.is_empty());
    assert_eq!(h.focus, Focus::Window);
    // Down does nothing there; Up leaves it; Down from the row above lands on it
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Window);
    press(&mut h, &[Key::Up, Key::Down]);
    assert_eq!(h.focus, Focus::Window);
    press(&mut h, &[Key::Back]);
    assert_eq!(h.focus, Focus::Bar(Item::Movies));
    // TV keeps its own window; Movies' stays as chosen
    press(&mut h, &[Key::Right]);
    assert_eq!(h.top, [Window::Week, crate::library::DEFAULT_TOP]);
}

#[test]
fn top_rated_is_left_out_while_the_core_can_t_rank_or_the_shelf_is_empty() {
    let mut h = Home::with_settings(tern_api::fake::FakeCore::new().settings());
    // not yet: left out
    stock(&mut h, Kind::Films, Vec::new(), films(100, 5), None);
    assert_eq!(h.content[0].rows.len(), 1);
    // an empty shelf with an empty Top rated: nothing to show but that
    let mut h = Home::with_settings(tern_api::fake::FakeCore::new().settings());
    stock(
        &mut h,
        Kind::Films,
        Vec::new(),
        Vec::new(),
        Some(Vec::new()),
    );
    assert!(h.content[0].rows.is_empty());
    assert_eq!(h.content[0].state(None), ShelfState::Empty);
}

#[test]
fn an_arrival_s_notice_shows_its_time_and_goes_and_takes_no_key() {
    let mut h = home_with(5, 5);
    let a = lib::Arrival {
        kind: Kind::Films,
        tmdb_id: 3,
        title: "Low Tide".into(),
        year: Some(2021),
        episode: None,
        count: 1,
        item: ItemId(3),
        requested: true,
    };
    let focus = h.focus;
    assert!(h.arrived(&a, NOW));
    assert_eq!(h.focus, focus);
    assert_eq!(
        h.notices.shown().map(|n| (n.lead, n.text.as_str())),
        Some(("Downloaded:", "Low Tide"))
    );
    // the loop wakes when it is to go
    let until = NOW + crate::arrivals::SHOWN_FOR;
    assert!(h.next_deadline(NOW).is_some_and(|d| d <= until));
    // keys act as ever under it
    press(&mut h, &[Key::Right]);
    assert_eq!(h.focus, Focus::Hero(HeroButton::Details));
    let (changed, _) = h.tick(until);
    assert!(changed);
    assert!(h.notices.shown().is_none());
}

/// What opening a film's screen asks: its file only (or nothing).
pub(crate) fn only_its_file(a: &[Action]) -> bool {
    a.iter().all(|x| matches!(x, Action::AskFileInfo(_)))
}

/// How full the picture cache is asks for a frame only on Settings, and once its words change.
#[test]
fn the_picture_cache_filling_draws_only_on_settings() {
    use tern_api::library::{MatchActivity, MatchCounts, MatchProgress};
    let mut h = crate::testing::home_with(3, 3);
    let held = |mb: u64| MatchProgress {
        activity: MatchActivity::Done,
        films: MatchCounts::default(),
        shows: MatchCounts::default(),
        pictures: 0,
        picture_bytes: mb << 20,
        pictures_to_fetch: 0,
    };
    assert!(!h.matching(&held(10), NOW));
    h.overlay = Some(Overlay::Settings);
    assert!(!h.matching(&held(10), NOW), "nothing new");
    assert!(h.matching(&held(11), NOW));
    h.overlay = None;
    assert!(!h.matching(&held(12), NOW));
}
