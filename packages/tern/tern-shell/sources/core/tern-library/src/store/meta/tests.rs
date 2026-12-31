// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The store's TMDB part on scratch files: groups (by the migration and by new files),
//! when a group needs TMDB, titles with their people, seasons and episodes, shows grouped,
//! and the pictures' cache rows.

use super::*;
use crate::recognise::{PlaceKind, recognise};
use crate::sqlite::Connection;
use crate::store::{FileId, Kind, MIGRATIONS, Order, PlaceId, SearchTarget};
use crate::testutil::{Scratch, no_sqlite};
use std::path::Path;

const DAY: i64 = 24 * 3600;
const NOW: i64 = 1_900_000_000;

fn add(lib: &mut Library, place: PlaceId, rel: &str, seen: i64) -> FileId {
    let id = lib
        .add_file(place, rel.as_bytes(), 1000, 0, seen)
        .expect("add");
    lib.put_recognised(id, &recognise(rel, PlaceKind::Auto))
        .expect("recognised");
    id
}

fn pic(path: &str, size: &'static str) -> Option<PictureRef> {
    Some(PictureRef {
        path: path.into(),
        size,
    })
}

/// The row of the picture `path` at `size`, made if new.
fn named(lib: &mut Library, path: &str, size: &'static str) -> PictureId {
    lib.picture_ref(pic(path, size).as_ref())
        .expect("row")
        .expect("made")
}

fn film_record(tmdb: i64) -> TitleRecord {
    TitleRecord {
        tmdb,
        imdb: Some("tt0000501".into()),
        title: "The Paper Boat".into(),
        original_title: Some("Le Bateau de Papier".into()),
        year: Some(2011),
        date: Some("2011-04-02".into()),
        overview: Some("A boat sails.".into()),
        runtime: Some(104),
        genres: vec!["Drama".into(), "Adventure".into()],
        certification: Some("PG".into()),
        poster: pic("/p.jpg", "w342"),
        backdrop: pic("/b.jpg", "original"),
        logo: None,
        cast: (0..25)
            .map(|i| {
                (
                    100 + i,
                    format!("Actor {i}"),
                    Some(format!("Role {i}")),
                    (i % 2 == 0).then(|| PictureRef {
                        path: format!("/actor{i}.jpg"),
                        size: crate::tmdb::api::PROFILE,
                    }),
                )
            })
            .collect(),
        directors: vec![(200, "Dara Quill".into())],
        writers: vec![(201, "Eli Stone".into()), (200, "Dara Quill".into())],
        collection: None,
    }
}

fn task_names(lib: &mut Library, now: i64, lang: &str) -> Vec<(String, Need)> {
    lib.groups_to_match(now, lang, 100)
        .expect("tasks")
        .into_iter()
        .map(|t| (t.name, t.need))
        .collect()
}

#[test]
fn the_migration_groups_what_was_recognised_as_rust_does() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("meta-migrate");
    let names = [
        "The Paper Boat (2011)/The Paper Boat (2011) 1080p.mkv",
        "The Paper Boat (2011)/the paper boat (2011) 2160p.mkv",
        "Quiet Meadow {tmdb-77}.mkv",
        "Harbour Lights/Season 1/Harbour Lights S01E01.mkv",
        "Harbour Lights/Season 1/Harbour Lights S01E02.mkv",
        "Old Song [imdbid-tt0000042].mkv",
        "random clip.txt.mkv",
    ];
    // a version 3 library, as step 1 left it
    {
        let conn = Connection::open_writable(&s.0).expect("open");
        for step in &MIGRATIONS[..3] {
            conn.execute_batch(step).expect("step");
        }
        conn.execute_batch(&format!(
            "PRAGMA user_version = 3; PRAGMA application_id = {};",
            crate::store::APPLICATION_ID
        ))
        .expect("pragmas");
        conn.execute_batch("INSERT INTO places (id, root) VALUES (1, X'2F6D');")
            .expect("place");
        for (i, n) in names.iter().enumerate() {
            let (kind, title, year, season, episode, tmdb, imdb) =
                match recognise(n, PlaceKind::Auto) {
                    crate::recognise::Recognised::Film(f) => {
                        (1, f.title, f.year, None, None, f.ids.tmdb, f.ids.imdb)
                    }
                    crate::recognise::Recognised::Episode(e) => (
                        2,
                        e.show,
                        e.year,
                        e.season,
                        e.episodes.first().copied(),
                        e.ids.tmdb,
                        e.ids.imdb,
                    ),
                    crate::recognise::Recognised::Unknown { name } => {
                        (0, name, None, None, None, None, None)
                    }
                };
            let opt = |v: Option<String>| v.map_or("NULL".into(), |v| format!("'{v}'"));
            let num = |v: Option<u32>| v.map_or("NULL".into(), |v| v.to_string());
            conn.execute_batch(&format!(
                "INSERT INTO files (id, place, path, size, mtime, first_seen) \
                 VALUES ({id}, 1, X'{hex}', 1, 0, 0); \
                 INSERT INTO recognised (file, rules, kind, title, year, season, episode, tmdb, imdb) \
                 VALUES ({id}, 1, {kind}, '{title}', {year}, {season}, {episode}, {tmdb}, {imdb});",
                id = i + 1,
                hex = n.bytes().map(|b| format!("{b:02X}")).collect::<String>(),
                title = title.replace('\'', "''"),
                year = num(year.map(u32::from)),
                season = num(season.map(u32::from)),
                episode = num(episode.map(u32::from)),
                tmdb = num(tmdb),
                imdb = opt(imdb),
            ))
            .expect("rows");
        }
    }
    let mut lib = Library::open(&s.0).expect("migrated");
    assert_eq!(lib.schema_version(), Ok(MIGRATIONS.len() as i64));
    // the groups the SQL made are those Rust makes for the same names
    let mut want: Vec<String> = names
        .iter()
        .filter_map(|n| group_key(&recognise(n, PlaceKind::Auto)))
        .map(|k| k.key)
        .collect();
    want.sort();
    want.dedup();
    let mut got = lib
        .stmt("SELECT key FROM groups ORDER BY key")
        .expect("stmt")
        .query(&[], |r| r.text(0))
        .expect("keys");
    got.sort();
    assert_eq!(got, want);
    // a film, a film by its TMDB id, one by its IMDb id, a show, and the odd name (a film)
    assert_eq!(got.len(), 5, "{got:?}");
    // a file added after the migration lands in the same group
    let before = lib.files_of_group(GroupId(1)).expect("files").len();
    let new = add(
        &mut lib,
        PlaceId(1),
        "The Paper Boat (2011)/The.Paper.Boat.2011.720p.mkv",
        5,
    );
    let g = lib.item(new).expect("item").map(|(i, _)| i.group);
    let paper = lib
        .stmt("SELECT grp FROM recognised WHERE file = 1")
        .expect("stmt")
        .query_one(&[], |r| r.int(0))
        .expect("grp");
    assert_eq!(g.flatten().map(|(g, _)| g.0), paper);
    assert!(
        lib.files_of_group(GroupId(paper.unwrap_or(0)))
            .expect("files")
            .len()
            > before.min(2)
    );
    let tasks = lib.groups_to_match(NOW, "en-US", 10).expect("tasks");
    let quiet = tasks
        .iter()
        .find(|t| t.tmdb == Some(77))
        .expect("the id kept");
    assert_eq!(quiet.need, Need::Match);
    assert!(tasks.iter().any(|t| t.imdb.as_deref() == Some("tt0000042")));
}

#[test]
fn when_a_group_needs_tmdb() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("meta-when");
    let mut lib = Library::open(&s.0).expect("open");
    let place = lib.place(Path::new("/m")).expect("place");
    add(&mut lib, place, "The Paper Boat (2011).mkv", 1);
    add(&mut lib, place, "Quiet Meadow (2004).mkv", 2);
    let tasks = lib.groups_to_match(NOW, "en-US", 10).expect("tasks");
    assert_eq!(tasks.len(), 2);
    let (paper, quiet) = (tasks[0].id, tasks[1].id);
    assert_eq!(
        (tasks[0].name.as_str(), tasks[0].year),
        ("The Paper Boat", Some(2011))
    );

    let title = lib
        .put_title(TitleKind::Film, &film_record(501), "en-US", NOW)
        .expect("title");
    lib.set_matched(paper, title, NOW).expect("matched");
    lib.set_unmatched(quiet, NOW).expect("unmatched");
    assert!(task_names(&mut lib, NOW + DAY, "en-US").is_empty());
    // unmatched: again after a week
    assert_eq!(
        task_names(&mut lib, NOW + 7 * DAY + 1, "en-US"),
        [("Quiet Meadow".to_string(), Need::Match)]
    );
    // matched: again after 150 days, or in another language
    let refresh = NOW + 150 * DAY + 1;
    assert!(
        task_names(&mut lib, refresh, "en-US")
            .contains(&("The Paper Boat".into(), Need::Refresh { tmdb: 501 }))
    );
    assert!(
        task_names(&mut lib, NOW + DAY, "fr-FR")
            .contains(&("The Paper Boat".into(), Need::Refresh { tmdb: 501 }))
    );
    assert_eq!(lib.group_state(paper), Ok(Some(MatchCode::Matched)));
    assert_eq!(lib.title_of_group(paper), Ok(Some(title)));
    assert_eq!(lib.title_of_group(quiet), Ok(None));
    // a refresh that failed (not a 404): matched still, and due again only a day later
    lib.refresh_failed(paper, refresh).expect("failed");
    assert_eq!(lib.group_state(paper), Ok(Some(MatchCode::Matched)));
    assert_eq!(lib.title_of_group(paper), Ok(Some(title)));
    let papers = |lib: &mut Library, now: i64, lang: &str| {
        task_names(lib, now, lang)
            .iter()
            .filter(|(n, _)| n == "The Paper Boat")
            .count()
    };
    assert_eq!(papers(&mut lib, refresh, "en-US"), 0);
    assert_eq!(papers(&mut lib, refresh + DAY / 2, "en-US"), 0);
    assert_eq!(papers(&mut lib, refresh + DAY + 1, "en-US"), 1);
    // failed in the very second the title was fetched: still not due at once
    lib.set_matched(paper, title, NOW).expect("matched");
    assert_eq!(papers(&mut lib, NOW, "fr-FR"), 1, "the language changed");
    lib.refresh_failed(paper, NOW).expect("failed");
    assert_eq!(papers(&mut lib, NOW, "fr-FR"), 0);
    assert_eq!(papers(&mut lib, NOW + DAY + 2, "fr-FR"), 1);
    // an unmatched group isn't made matched by it
    lib.refresh_failed(quiet, NOW).expect("no-op");
    assert_eq!(lib.group_state(quiet), Ok(Some(MatchCode::Unmatched)));
}

/// TMDB's 6 months: a title's pictures are fetched again after `REFRESH_AFTER`, and any
/// file is dropped after `PICTURE_KEPT_AT_MOST` (a still among them), fetched again when
/// asked.
#[test]
fn old_pictures_are_fetched_again_or_dropped() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("meta-old-pictures");
    let mut lib = Library::open(&s.0).expect("open");
    let place = lib.place(Path::new("/m")).expect("place");
    add(&mut lib, place, "The Paper Boat (2011).mkv", 1);
    let g = lib.groups_to_match(NOW, "en-US", 1).expect("tasks")[0].id;
    let t = lib
        .put_title(TitleKind::Film, &film_record(501), "en-US", NOW)
        .expect("title");
    lib.set_matched(g, t, NOW).expect("matched");
    let todo = lib.pictures_to_fetch(NOW, 10).expect("todo");
    let (poster, backdrop) = (todo[0].id, todo[1].id);
    lib.picture_fetched(poster, "bb/bb00000000000002", 500, NOW)
        .expect("fetched");
    lib.picture_fetched(backdrop, "aa/aa00000000000001", 700, NOW + 100 * DAY)
        .expect("fetched");
    let refresh = to_i64(REFRESH_AFTER.as_secs());
    let ids = |lib: &mut Library, now: i64| -> Vec<PictureId> {
        lib.pictures_to_fetch(now, 10)
            .expect("todo")
            .iter()
            .map(|p| p.id)
            .collect()
    };
    assert_eq!(ids(&mut lib, NOW + refresh), vec![]);
    assert_eq!(ids(&mut lib, NOW + refresh + 1), vec![poster]);
    // fetched again: fresh for another 150 days
    lib.picture_fetched(poster, "bb/bb00000000000002", 500, NOW + refresh + 1)
        .expect("fetched");
    assert_eq!(ids(&mut lib, NOW + refresh + 1), vec![]);
    // kept six months without TMDB: dropped, and fetched anew by itself, as it is the title's
    let keep = to_i64(PICTURE_KEPT_AT_MOST.as_secs());
    assert_eq!(lib.drop_old_pictures(NOW + 100 * DAY + keep), Ok(vec![]));
    let gone = lib
        .drop_old_pictures(NOW + 100 * DAY + keep + 1)
        .expect("dropped");
    assert_eq!(gone, vec![(backdrop, "aa/aa00000000000001".to_string())]);
    let row = lib.picture(backdrop).expect("row").expect("there");
    assert_eq!(row.file, None);
    assert_eq!(lib.pictures_bytes(), Ok(500));
    assert!(ids(&mut lib, NOW + 100 * DAY + keep + 1).contains(&backdrop));
}

#[test]
fn titles_people_and_items() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("meta-titles");
    let mut lib = Library::open(&s.0).expect("open");
    let place = lib.place(Path::new("/m")).expect("place");
    let file = add(&mut lib, place, "The Paper Boat (2011).mkv", 1);
    let group = lib.groups_to_match(NOW, "en-US", 1).expect("tasks")[0].id;
    let id = lib
        .put_title(TitleKind::Film, &film_record(501), "en-US", NOW)
        .expect("title");
    lib.set_matched(group, id, NOW).expect("matched");
    let (item, _) = lib.item(file).expect("read").expect("there");
    assert_eq!(item.group, Some((group, MatchCode::Matched)));
    let t = item.title.expect("its title");
    assert_eq!(
        (t.tmdb, t.title.as_str(), t.year, t.runtime),
        (501, "The Paper Boat", Some(2011), Some(104))
    );
    assert_eq!(t.genres, ["Drama", "Adventure"]);
    assert_eq!(t.certification.as_deref(), Some("PG"));
    assert_eq!(t.cast.len(), CAST_KEPT, "the top billed only");
    assert_eq!(
        (&t.cast[0].name, t.cast[0].character.as_deref()),
        (&"Actor 0".to_string(), Some("Role 0"))
    );
    assert_eq!(t.cast[1].profile, None, "TMDB has none of Actor 1");
    assert_eq!(t.directors, ["Dara Quill"]);
    assert_eq!(t.writers, ["Eli Stone", "Dara Quill"]);
    // the portraits are rows of their own, not fetched until a UI asks
    let Some(portrait) = t.cast[0].profile else {
        panic!("Actor 0's portrait")
    };
    let row = lib.picture(portrait).expect("read").expect("its row");
    assert_eq!(
        (row.path.as_str(), row.size.as_str(), row.file.as_deref()),
        ("/actor0.jpg", "w185", None)
    );
    let due = lib
        .pictures_to_fetch(NOW, 100)
        .expect("due")
        .into_iter()
        .map(|p| p.id)
        .collect::<Vec<_>>();
    assert!(!due.contains(&portrait), "not wanted yet");
    // named by its credit: not dropped as unused
    lib.drop_unused_pictures(&[]).expect("swept");
    assert!(lib.picture(portrait).expect("read").is_some());
    assert!(t.poster.is_some() && t.backdrop.is_some() && t.logo.is_none());
    // fetched again: replaced, its credits rewritten, the same id
    let mut again = film_record(501);
    again.cast.truncate(1);
    again.title = "The Paper Boat (Restored)".into();
    assert_eq!(
        lib.put_title(TitleKind::Film, &again, "en-US", NOW + 1),
        Ok(id)
    );
    let rows = lib.list(Kind::Films, Order::Title, 10).expect("list");
    let t = rows[0].title.as_ref().expect("title");
    assert_eq!(
        (t.title.as_str(), t.cast.len()),
        ("The Paper Boat (Restored)", 1)
    );
    // a show of the same TMDB number is another title
    let show = lib
        .put_title(TitleKind::Show, &film_record(501), "en-US", NOW)
        .expect("show");
    assert_ne!(show, id);
}

#[test]
fn shows_grouped_their_seasons_and_episodes() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("meta-shows");
    let mut lib = Library::open(&s.0).expect("open");
    let place = lib.place(Path::new("/m")).expect("place");
    for (n, seen) in [("S01E01", 1), ("S01E02", 2), ("S02E01", 3)] {
        add(
            &mut lib,
            place,
            &format!("Harbour Lights/Harbour Lights {n}.mkv"),
            seen,
        );
    }
    add(&mut lib, place, "Night Ferry/Night Ferry S01E01.mkv", 9);
    let shows = lib.show_list(Order::Title, 10).expect("shows");
    assert_eq!(
        shows
            .iter()
            .map(|s| (s.name.as_str(), s.episodes, s.seasons))
            .collect::<Vec<_>>(),
        [("Harbour Lights", 3, 2), ("Night Ferry", 1, 1)]
    );
    let added = lib.show_list(Order::Added, 10).expect("shows");
    assert_eq!(added[0].name, "Night Ferry");
    let g = shows[0].group;
    assert_eq!(
        lib.seasons_needed(g, "en-US", NOW),
        Ok(vec![]),
        "not matched yet"
    );
    let t = lib
        .put_title(
            TitleKind::Show,
            &TitleRecord {
                tmdb: 701,
                title: "Harbour Lights".into(),
                ..TitleRecord::default()
            },
            "en-US",
            NOW,
        )
        .expect("title");
    lib.set_matched(g, t, NOW).expect("matched");
    assert_eq!(lib.seasons_needed(g, "en-US", NOW), Ok(vec![1, 2]));
    assert_eq!(
        lib.shows_needing_seasons("en-US", NOW, 10),
        Ok(vec![(g, 701)])
    );
    lib.put_season(
        t,
        &SeasonRecord {
            number: 1,
            name: Some("Season 1".into()),
            poster: pic("/s1.jpg", "w342"),
            episodes: vec![EpisodeRecord {
                number: 2,
                name: Some("Tide".into()),
                runtime: Some(44),
                still: pic("/e2.jpg", "w300"),
                ..EpisodeRecord::default()
            }],
            ..SeasonRecord::default()
        },
        "en-US",
        NOW,
    )
    .expect("season");
    assert_eq!(lib.seasons_needed(g, "en-US", NOW), Ok(vec![2]));
    assert_eq!(lib.seasons_needed(g, "fr-FR", NOW), Ok(vec![1, 2]));
    let month = NOW + 30 * DAY;
    assert_eq!(lib.seasons_needed(g, "en-US", month), Ok(vec![2]));
    let old = NOW + to_i64(REFRESH_AFTER.as_secs()) + 1;
    assert_eq!(lib.seasons_needed(g, "en-US", old), Ok(vec![1, 2]), "old");
    let eps = lib.episodes_of(g).expect("episodes");
    assert_eq!(eps.len(), 3);
    assert_eq!(eps[0].episode, None, "E01 not in TMDB's season");
    let e2 = eps[1].episode.as_ref().expect("E02's");
    assert_eq!((e2.name.as_deref(), e2.runtime), (Some("Tide"), Some(44)));
    assert!(e2.still.is_some());
    assert_eq!(
        eps[1].title.as_ref().map(|t| t.tmdb),
        Some(701),
        "the show's details"
    );
    let seasons = lib.seasons_of(t).expect("seasons");
    assert_eq!(seasons.len(), 1);
    assert_eq!(
        (seasons[0].number, seasons[0].name.as_deref()),
        (1, Some("Season 1"))
    );
    let one = lib.show(g).expect("show").expect("there");
    assert_eq!(one.title.map(|t| t.tmdb), Some(701));
    assert_eq!(lib.show(GroupId(999)), Ok(None));
}

#[test]
fn pictures_wanted_fetched_and_dropped_oldest_first() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("meta-pictures");
    let mut lib = Library::open(&s.0).expect("open");
    let place = lib.place(Path::new("/m")).expect("place");
    add(&mut lib, place, "The Paper Boat (2011).mkv", 1);
    let g = lib.groups_to_match(NOW, "en-US", 1).expect("tasks")[0].id;
    let rec = film_record(501);
    let t = lib
        .put_title(TitleKind::Film, &rec, "en-US", NOW)
        .expect("title");
    // not matched: its pictures aren't fetched
    assert_eq!(lib.pictures_to_fetch(NOW, 10).map(|v| v.len()), Ok(0));
    lib.set_matched(g, t, NOW).expect("matched");
    let todo = lib.pictures_to_fetch(NOW, 10).expect("todo");
    assert_eq!(
        todo.iter()
            .map(|p| (p.path.as_str(), p.size.as_str()))
            .collect::<Vec<_>>(),
        [("/p.jpg", "w342"), ("/b.jpg", "original")]
    );
    let (poster, backdrop) = (todo[0].id, todo[1].id);
    // asked for: first
    lib.want_picture(backdrop).expect("want");
    let first = &lib.pictures_to_fetch(NOW, 1).expect("todo")[0];
    assert_eq!((first.id, first.wanted), (backdrop, true));
    lib.picture_fetched(backdrop, "aa/aa00000000000001", 700, NOW)
        .expect("fetched");
    lib.picture_fetched(poster, "bb/bb00000000000002", 500, NOW + 10)
        .expect("fetched");
    assert_eq!(lib.pictures_bytes(), Ok(1200));
    assert_eq!(lib.groups_of_picture(poster), Ok(vec![g]));
    assert_eq!(lib.pictures_to_fetch(NOW, 10).map(|v| v.len()), Ok(0));
    // used recently: kept; the backdrop is older and goes
    let used = |lib: &mut Library| lib.picture(backdrop).expect("row").expect("there").used;
    lib.touch_picture(backdrop, NOW + DAY).expect("touch");
    assert_eq!(used(&mut lib), NOW, "used within the day: not written");
    lib.touch_picture(backdrop, NOW + DAY + 5).expect("touch");
    assert_eq!(used(&mut lib), NOW + DAY + 5);
    lib.touch_picture(backdrop, NOW + DAY + 3600)
        .expect("not written again");
    assert_eq!(used(&mut lib), NOW + DAY + 5);
    assert_eq!(lib.evict_pictures(2000, NOW + DAY), Ok(vec![]));
    let gone = lib.evict_pictures(700, NOW + DAY).expect("evict");
    assert_eq!(gone, vec![(poster, "bb/bb00000000000002".to_string())]);
    assert_eq!(lib.pictures_bytes(), Ok(700));
    // dropped: fetched again only when asked
    assert_eq!(lib.pictures_to_fetch(NOW, 10).map(|v| v.len()), Ok(0));
    lib.want_picture(poster).expect("want");
    assert_eq!(lib.pictures_to_fetch(NOW, 10).map(|v| v.len()), Ok(1));
    // failures: not wanted any more, and given up after three
    for _ in 0..PICTURE_TRIES {
        lib.want_picture(poster).expect("want");
        lib.picture_failed(poster).expect("failed");
    }
    lib.want_picture(poster).expect("want");
    assert_eq!(lib.pictures_to_fetch(NOW, 10).map(|v| v.len()), Ok(0));
    let row = lib.picture(poster).expect("row").expect("there");
    assert_eq!((row.file, row.failures), (None, PICTURE_TRIES));
    assert_eq!(lib.picture(PictureId(999)), Ok(None));
}

/// The rows of pictures nothing names (an Explore list's films that went, a chooser's
/// listing closed, a film's details forgotten) go at a round's start: no file, not wanted,
/// named by no title, season, episode or Explore film, and not kept for a UI. Those named,
/// wanted, kept or with a file stay; a file's row goes once the cache drops the file. Many
/// such rows don't change what is to fetch.
#[test]
fn pictures_nothing_names_are_dropped() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("meta-unused-pictures");
    let mut lib = Library::open(&s.0).expect("open");
    let place = lib.place(Path::new("/m")).expect("place");
    add(&mut lib, place, "The Paper Boat (2011).mkv", 1);
    add(
        &mut lib,
        place,
        "Harbour Lights/Harbour Lights S01E02.mkv",
        2,
    );
    let tasks = lib.groups_to_match(NOW, "en-US", 10).expect("tasks");
    let group = |kind| tasks.iter().find(|t| t.kind == kind).expect("group").id;
    let film = lib
        .put_title(TitleKind::Film, &film_record(501), "en-US", NOW)
        .expect("film");
    lib.set_matched(group(TitleKind::Film), film, NOW)
        .expect("matched");
    let show = lib
        .put_title(
            TitleKind::Show,
            &TitleRecord {
                tmdb: 701,
                title: "Harbour Lights".into(),
                ..TitleRecord::default()
            },
            "en-US",
            NOW,
        )
        .expect("show");
    lib.set_matched(group(TitleKind::Show), show, NOW)
        .expect("matched");
    lib.put_season(
        show,
        &SeasonRecord {
            number: 1,
            poster: pic("/s1.jpg", "w342"),
            episodes: vec![EpisodeRecord {
                number: 2,
                still: pic("/e2.jpg", "w300"),
                ..EpisodeRecord::default()
            }],
            ..SeasonRecord::default()
        },
        "en-US",
        NOW,
    )
    .expect("season");
    lib.put_explore(
        TitleKind::Film,
        "popular",
        "en-US",
        None,
        NOW,
        &[crate::store::ratings::ExploreRecord {
            tmdb: 910_001,
            title: "Glass Harbour".into(),
            poster: pic("/x.jpg", "w342"),
            ..Default::default()
        }],
    )
    .expect("explore");
    let poster = named(&mut lib, "/p.jpg", "w342");
    let backdrop = named(&mut lib, "/b.jpg", "original");
    let season = named(&mut lib, "/s1.jpg", "w342");
    let still = named(&mut lib, "/e2.jpg", "w300");
    let explore = named(&mut lib, "/x.jpg", "w342");
    let due = |lib: &mut Library| -> Vec<PictureId> {
        let mut v: Vec<PictureId> = lib
            .pictures_to_fetch(NOW, 100)
            .expect("todo")
            .iter()
            .map(|p| p.id)
            .collect();
        v.sort();
        v
    };
    let before = due(&mut lib);
    let mut expected = vec![poster, backdrop, still];
    expected.sort();
    assert_eq!(before, expected);
    // a few thousand rows nothing names (as Explore's lists and choosers leave them)
    let unnamed: Vec<PictureRef> = (0..3000)
        .map(|i| PictureRef {
            path: format!("/u{i}.jpg"),
            size: "w342",
        })
        .collect();
    let unnamed = lib.picture_rows(&unnamed).expect("rows");
    assert_eq!(unnamed.len(), 3000);
    let wanted = named(&mut lib, "/w.jpg", "w342");
    lib.want_picture(wanted).expect("want");
    let with_file = named(&mut lib, "/f.jpg", "w342");
    lib.picture_fetched(with_file, "ff/ff00000000000001", 100, NOW)
        .expect("fetched");
    let kept = named(&mut lib, "/k.jpg", "w342");
    // the same to fetch, the wanted one first
    let mut with_wanted = expected.clone();
    with_wanted.push(wanted);
    with_wanted.sort();
    assert_eq!(due(&mut lib), with_wanted);
    assert_eq!(lib.pictures_to_fetch(NOW, 1).expect("todo")[0].id, wanted);
    assert_eq!(
        lib.match_tally(NOW, "en-US").map(|t| t.pictures_to_fetch),
        Ok(4)
    );
    // swept: the 3000; the rest stay
    assert_eq!(lib.drop_unused_pictures(&[kept]), Ok(3000));
    for id in [&unnamed[0], &unnamed[2999]] {
        assert_eq!(lib.picture(*id), Ok(None));
    }
    for id in [
        poster, backdrop, season, still, explore, wanted, with_file, kept,
    ] {
        assert!(lib.picture(id).expect("read").is_some(), "{id:?}");
    }
    assert_eq!(lib.drop_unused_pictures(&[kept]), Ok(0));
    // the cache drops the file: its row goes at the next sweep, as the one no longer kept;
    // a title's picture dropped stays (fetched again when asked)
    lib.picture_fetched(poster, "pp/pp00000000000001", 100, NOW)
        .expect("fetched");
    let gone = lib.evict_pictures(0, NOW + DAY).expect("evict");
    assert_eq!(gone.len(), 2);
    assert_eq!(lib.drop_unused_pictures(&[]), Ok(2));
    assert_eq!(lib.picture(with_file), Ok(None));
    assert_eq!(lib.picture(kept), Ok(None));
    assert!(lib.picture(poster).expect("read").is_some());
    // a wanted one fetched, then dropped by the cache: not wanted any more, it goes
    lib.picture_fetched(wanted, "ww/ww00000000000001", 100, NOW)
        .expect("fetched");
    lib.evict_pictures(0, NOW + DAY).expect("evict");
    assert_eq!(lib.drop_unused_pictures(&[]), Ok(1));
    assert_eq!(lib.picture(wanted), Ok(None));
    // the Explore list gone, its film's picture goes too
    lib.put_explore(TitleKind::Film, "popular", "en-US", None, NOW, &[])
        .expect("emptied");
    assert_eq!(lib.drop_unused_pictures(&[]), Ok(1));
    assert_eq!(lib.picture(explore), Ok(None));
    // ids are never used again
    let again = named(&mut lib, "/x.jpg", "w342");
    assert!(again.0 > kept.0);
}

/// A new backdrop size keeps each backdrop's file (shown) until the new one comes: the row
/// is due as a refresh is, and its file isn't old enough to be dropped.
#[test]
fn a_new_backdrop_size_keeps_the_file_until_the_new_one_comes() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("meta-backdrop-kept");
    let mut lib = Library::open(&s.0).expect("open");
    let place = lib.place(Path::new("/m")).expect("place");
    add(&mut lib, place, "The Paper Boat (2011).mkv", 1);
    let g = lib.groups_to_match(NOW, "en-US", 1).expect("tasks")[0].id;
    let t = lib
        .put_title(TitleKind::Film, &film_record(501), "en-US", NOW)
        .expect("title");
    lib.set_matched(g, t, NOW).expect("matched");
    let todo = lib.pictures_to_fetch(NOW, 10).expect("todo");
    let (poster, backdrop) = (todo[0].id, todo[1].id);
    lib.picture_fetched(backdrop, "aa/aa00000000000001", 700, NOW)
        .expect("fetched");
    let later = NOW + 10 * DAY;
    assert_eq!(lib.use_backdrop_size("w1920", later), Ok(vec![]));
    assert_eq!(lib.drop_old_pictures(later), Ok(vec![]));
    let row = lib.picture(backdrop).expect("read").expect("there");
    assert_eq!(
        (row.size.as_str(), row.file.as_deref()),
        ("w1920", Some("aa/aa00000000000001"))
    );
    let ids: Vec<PictureId> = lib
        .pictures_to_fetch(later, 10)
        .expect("todo")
        .iter()
        .map(|p| p.id)
        .collect();
    assert_eq!(ids, vec![poster, backdrop]);
    // a row never fetched moves as it was: due as never fetched
    assert_eq!(lib.use_backdrop_size("w1280", later), Ok(vec![]));
    lib.picture_dropped(backdrop).expect("dropped");
    assert_eq!(lib.use_backdrop_size("original", later), Ok(vec![]));
    assert!(
        lib.pictures_to_fetch(later, 10)
            .expect("todo")
            .iter()
            .any(|p| p.id == backdrop)
    );
}

/// What the search indexes: each film once (its first file), each show once, with TMDB's
/// title and original title once matched; nothing missing; the store's version moving when
/// another connection writes.
#[test]
fn search_keys_one_per_title_with_its_names() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("meta-search");
    let mut lib = Library::open(&s.0).expect("open");
    let place = lib.place(Path::new("/m")).expect("place");
    let first = add(&mut lib, place, "The Paper Boat (2011) 1080p.mkv", 1);
    add(&mut lib, place, "The Paper Boat (2011) 2160p.mkv", 2);
    let meadow = add(&mut lib, place, "Quiet Meadow (2004).mkv", 3);
    for n in ["S01E01", "S01E02"] {
        add(
            &mut lib,
            place,
            &format!("Harbour Lights/Harbour Lights {n}.mkv"),
            4,
        );
    }
    add(&mut lib, place, "Night Ferry/Night Ferry S01E01.mkv", 5);
    let gone = add(&mut lib, place, "Gone Film (1990).mkv", 6);
    let clip = add(&mut lib, place, "random clip.mkv", 7);
    lib.set_missing(gone, 10).expect("missing");
    // the film matched: its TMDB title and its original
    let group = lib
        .item(first)
        .expect("read")
        .and_then(|(i, _)| i.group)
        .expect("grouped")
        .0;
    let t = lib
        .put_title(TitleKind::Film, &film_record(501), "en-US", NOW)
        .expect("title");
    lib.set_matched(group, t, NOW).expect("matched");
    let keys = lib.search_keys().expect("keys");
    let shows = lib.show_list(Order::Title, 10).expect("shows");
    let got: Vec<(SearchTarget, Vec<&str>, Option<u16>)> = keys
        .iter()
        .map(|k| {
            (
                k.target,
                k.names.iter().map(String::as_str).collect(),
                k.year,
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (
                SearchTarget::Film(first),
                vec!["The Paper Boat", "The Paper Boat", "Le Bateau de Papier"],
                Some(2011)
            ),
            (SearchTarget::Film(meadow), vec!["Quiet Meadow"], Some(2004)),
            // a film by its name alone
            (SearchTarget::Film(clip), vec!["random clip"], None),
            (
                SearchTarget::Show(shows[0].group),
                vec!["Harbour Lights"],
                None
            ),
            (
                SearchTarget::Show(shows[1].group),
                vec!["Night Ferry"],
                None
            ),
        ]
    );
    // another connection's write moves the version this one sees; its own don't count
    let v = lib.data_version().expect("version");
    assert_eq!(lib.data_version(), Ok(v));
    let mut other = Library::open(&s.0).expect("open again");
    other.set_watched(meadow, true, NOW).expect("a mark");
    assert_ne!(lib.data_version(), Ok(v));
}

/// The title's backdrop row (none: no title, or no backdrop).
fn backdrop_of(lib: &mut Library, title: i64) -> Option<PictureId> {
    lib.stmt("SELECT backdrop FROM titles WHERE id = ?1")
        .expect("statement")
        .query_one(&[Value::Int(title)], |r| r.opt_int(0))
        .expect("read")
        .flatten()
        .map(PictureId)
}

/// Step 11 (backdrops without text first): a title whose backdrop the user didn't pick is
/// due again at once, even one refreshed within the day; its old backdrop's file stays shown
/// until the new one is fetched; a title whose backdrop the user picked is left as it is.
#[test]
fn schema_11_chooses_backdrops_again_keeping_the_old_until_the_new_comes() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("meta-v11");
    let (boat, meadow, old, picked) = {
        let mut lib = Library::open(&s.0).expect("open");
        let place = lib.place(Path::new("/m")).expect("place");
        add(&mut lib, place, "The Paper Boat (2011).mkv", 1);
        add(&mut lib, place, "Quiet Meadow (2004).mkv", 2);
        let mut titles = Vec::new();
        for (task, tmdb) in lib
            .groups_to_match(NOW, "en-US", 10)
            .expect("tasks")
            .into_iter()
            .zip([501, 502])
        {
            let mut record = film_record(tmdb);
            record.backdrop = pic(&format!("/text{tmdb}.jpg"), "original");
            let t = lib
                .put_title(TitleKind::Film, &record, "en-US", NOW)
                .expect("title");
            lib.set_matched(task.id, t, NOW).expect("matched");
            titles.push(t);
        }
        let (boat, meadow) = (titles[0], titles[1]);
        let old = backdrop_of(&mut lib, boat).expect("a backdrop");
        lib.picture_fetched(old, "aa/aa00000000000001", 700, NOW)
            .expect("fetched");
        // the user picks the meadow's backdrop
        let picked = lib
            .picture_rows(&[PictureRef {
                path: "/mine.jpg".into(),
                size: "original",
            }])
            .expect("rows")[0];
        lib.picture_fetched(picked, "bb/bb00000000000001", 700, NOW)
            .expect("fetched");
        assert_eq!(
            lib.set_artwork(meadow, None, Some(picked), ("w342", "original")),
            Ok(true)
        );
        (boat, meadow, old, picked)
    };
    // a library of schema 10 (the steps before are the same; step 13's columns and step
    // 14's, 16's, 17's, 18's and 20's tables undone, as they can't run twice)
    Connection::open_writable(&s.0)
        .expect("open")
        .execute_batch(
            "ALTER TABLE ratings DROP COLUMN imdb_at;
             ALTER TABLE ratings DROP COLUMN rt_critics_at;
             ALTER TABLE ratings DROP COLUMN rt_audience_at;
             DROP TABLE arr_hints;
             DROP TABLE runtimes; DROP TABLE air_times;
             DROP TABLE waiting_marks; DROP TABLE waiting_choices;
             DROP TABLE collections;
             DROP INDEX titles_by_collection;
             ALTER TABLE titles DROP COLUMN collection;
             PRAGMA user_version = 10;",
        )
        .expect("schema 10");
    let later = NOW + DAY / 2;
    let mut lib = Library::open(&s.0).expect("migrated");
    assert_eq!(lib.schema_version(), Ok(MIGRATIONS.len() as i64));
    // step 11 makes only the boat due (the meadow's backdrop is the user's); step 15 then
    // every matched title (its writers and portraits), each by its id
    let due = lib.groups_to_match(later, "en-US", 10).expect("tasks");
    assert_eq!(
        due.iter().map(|t| t.need).collect::<Vec<_>>(),
        [Need::Refresh { tmdb: 501 }, Need::Refresh { tmdb: 502 }]
    );
    // the meadow fetched again keeps the backdrop the user picked
    lib.put_title(TitleKind::Film, &film_record(502), "en-US", later)
        .expect("title");
    lib.set_matched(due[1].id, meadow, later).expect("matched");
    // its old backdrop there until it is fetched again
    assert_eq!(backdrop_of(&mut lib, boat), Some(old));
    let mut record = film_record(501);
    record.backdrop = pic("/plain501.jpg", "original");
    assert_eq!(
        lib.put_title(TitleKind::Film, &record, "en-US", later),
        Ok(boat)
    );
    lib.set_matched(due[0].id, boat, later).expect("matched");
    assert_eq!(lib.groups_to_match(later, "en-US", 10), Ok(vec![]));
    // the new backdrop in the old one's row: the old file shown, due to be fetched, not
    // dropped as old
    assert_eq!(backdrop_of(&mut lib, boat), Some(old));
    let row = lib.picture(old).expect("read").expect("there");
    assert_eq!(
        (row.path.as_str(), row.file.as_deref()),
        ("/plain501.jpg", Some("aa/aa00000000000001"))
    );
    assert_eq!(lib.drop_old_pictures(later), Ok(vec![]));
    assert!(
        lib.pictures_to_fetch(later, 10)
            .expect("todo")
            .iter()
            .any(|p| p.id == old)
    );
    lib.picture_fetched(old, "cc/cc00000000000001", 600, later)
        .expect("the new one came");
    assert!(
        !lib.pictures_to_fetch(later, 10)
            .expect("todo")
            .iter()
            .any(|p| p.id == old)
    );
    // the user's pick stays, and isn't fetched again
    assert_eq!(backdrop_of(&mut lib, meadow), Some(picked));
    // a refresh whose backdrop is the same keeps its row; one whose old backdrop has no
    // file gets a row of its own
    assert_eq!(
        lib.put_title(TitleKind::Film, &record, "en-US", later),
        Ok(boat)
    );
    assert_eq!(backdrop_of(&mut lib, boat), Some(old));
    lib.picture_dropped(old).expect("dropped");
    record.backdrop = pic("/plain501b.jpg", "original");
    lib.put_title(TitleKind::Film, &record, "en-US", later)
        .expect("title");
    let fresh = backdrop_of(&mut lib, boat).expect("a backdrop");
    assert_ne!(fresh, old);
    assert_eq!(
        lib.picture(old).expect("read").map(|r| r.path),
        Some("/plain501.jpg".into())
    );
}

/// Resetting the artwork: the user's choices undone, every picture's row gone with the files
/// they named (returned for the caller), Explore's lists gone, every matched title due again
/// at once; files left to remove until the caller says so. Fetched again, a title takes its
/// default artwork, not the one chosen before. Again: the same, with nothing left.
#[test]
fn resetting_the_artwork_undoes_the_choices_and_empties_the_cache() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("meta-reset");
    let mut lib = Library::open(&s.0).expect("open");
    let place = lib.place(Path::new("/m")).expect("place");
    add(&mut lib, place, "The Paper Boat (2011).mkv", 1);
    add(&mut lib, place, "Quiet Meadow (2004).mkv", 2);
    let mut titles = Vec::new();
    for (task, tmdb) in lib
        .groups_to_match(NOW, "en-US", 10)
        .expect("tasks")
        .into_iter()
        .zip([501, 502])
    {
        let mut record = film_record(tmdb);
        record.poster = pic(&format!("/p{tmdb}.jpg"), "w342");
        record.backdrop = pic(&format!("/b{tmdb}.jpg"), "original");
        let t = lib
            .put_title(TitleKind::Film, &record, "en-US", NOW)
            .expect("title");
        lib.set_matched(task.id, t, NOW).expect("matched");
        titles.push(t);
    }
    let (boat, meadow) = (titles[0], titles[1]);
    let default = backdrop_of(&mut lib, boat).expect("a backdrop");
    lib.picture_fetched(default, "aa/aa00000000000001", 700, NOW)
        .expect("fetched");
    let chosen = lib
        .picture_rows(&[
            PictureRef {
                path: "/mine.jpg".into(),
                size: "original",
            },
            PictureRef {
                path: "/myposter.jpg".into(),
                size: "w342",
            },
        ])
        .expect("rows");
    lib.picture_fetched(chosen[0], "bb/bb00000000000001", 700, NOW)
        .expect("fetched");
    assert_eq!(
        lib.set_artwork(
            meadow,
            Some(chosen[1]),
            Some(chosen[0]),
            ("w342", "original")
        ),
        Ok(true)
    );
    lib.put_explore(
        TitleKind::Film,
        "popular",
        "en-US/US/en",
        None,
        NOW,
        &[crate::store::ratings::ExploreRecord {
            tmdb: 910_001,
            title: "Glass Harbour".into(),
            poster: pic("/gh.jpg", "w342"),
            ..Default::default()
        }],
    )
    .expect("a list");
    assert_eq!(lib.groups_to_match(NOW + 1, "en-US", 10), Ok(vec![]));
    assert_eq!(lib.artwork_reset_pending(), Ok(false));

    let done = lib.reset_artwork().expect("reset");
    assert_eq!((done.titles, done.picked), (2, 1));
    assert!(done.pictures >= 6, "{}", done.pictures);
    assert_eq!(done.files, ["aa/aa00000000000001", "bb/bb00000000000001"]);
    assert_eq!(done.groups.len(), 2);
    assert!(done.groups.iter().all(|(_, k)| *k == TitleKind::Film));
    assert_eq!(lib.artwork_reset_pending(), Ok(true));
    // no picture, no choice, no Explore list; both due at once, by their ids
    assert_eq!(lib.picture(default), Ok(None));
    assert_eq!(lib.picture(chosen[0]), Ok(None));
    assert_eq!(backdrop_of(&mut lib, meadow), None);
    assert!(!lib.file_named("aa/aa00000000000001").expect("read"));
    assert_eq!(lib.explore_list("popular"), Ok(None));
    let picked: i64 = lib
        .stmt("SELECT count(*) FROM titles WHERE poster_picked + backdrop_picked > 0")
        .expect("statement")
        .query_one(&[], |r| r.int(0))
        .expect("read")
        .unwrap_or(-1);
    assert_eq!(picked, 0);
    let due = lib.groups_to_match(NOW + 1, "en-US", 10).expect("tasks");
    let mut needs: Vec<Need> = due.iter().map(|t| t.need).collect();
    needs.sort_by_key(|n| format!("{n:?}"));
    assert_eq!(
        needs,
        [Need::Refresh { tmdb: 501 }, Need::Refresh { tmdb: 502 }]
    );
    // fetched again: the default, not the one chosen before
    let mut record = film_record(502);
    record.backdrop = pic("/b502.jpg", "original");
    lib.put_title(TitleKind::Film, &record, "en-US", NOW + 2)
        .expect("again");
    let row = backdrop_of(&mut lib, meadow).and_then(|p| lib.picture(p).expect("read"));
    assert_eq!(row.map(|r| r.path), Some("/b502.jpg".to_string()));
    // the files removed: said so; again, nothing more to remove
    lib.artwork_reset_swept().expect("swept");
    assert_eq!(lib.artwork_reset_pending(), Ok(false));
    let again = lib.reset_artwork().expect("again");
    assert_eq!((again.picked, again.files.len()), (0, 0));
}

#[test]
fn a_season_still_airing_is_fetched_again_daily() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("meta-airing");
    let mut lib = Library::open(&s.0).expect("open");
    let place = lib.place(Path::new("/m")).expect("place");
    add(
        &mut lib,
        place,
        "Harbour Lights/Harbour Lights S01E01.mkv",
        1,
    );
    let g = lib.show_list(Order::Title, 10).expect("shows")[0].group;
    let title = TitleRecord {
        tmdb: 701,
        title: "Harbour Lights".into(),
        ..TitleRecord::default()
    };
    let t = lib
        .put_title(TitleKind::Show, &title, "en-US", NOW)
        .expect("title");
    lib.set_matched(g, t, NOW).expect("matched");
    // its last episode's day against the day it was fetched
    let season = |lib: &mut Library, days: i64| {
        let record = SeasonRecord {
            number: 1,
            episodes: vec![EpisodeRecord {
                number: 1,
                date: Some(crate::explore::iso_day(NOW + days * DAY)),
                ..EpisodeRecord::default()
            }],
            ..SeasonRecord::default()
        };
        lib.put_season(t, &record, "en-US", NOW).expect("season");
        [NOW + DAY / 2, NOW + DAY + 1].map(|now| {
            let one = lib.seasons_needed(g, "en-US", now).expect("asked");
            let all = lib.shows_needing_seasons("en-US", now, 10).expect("asked");
            assert_eq!(all.len(), one.len());
            !one.is_empty()
        })
    };
    assert_eq!(season(&mut lib, 7), [false, true], "to come");
    assert_eq!(season(&mut lib, -5), [false, true], "out lately");
    assert_eq!(season(&mut lib, -30), [false, false], "over");
    // no answer this time: what was fetched stays, and it isn't asked again at once
    season(&mut lib, 7);
    let later = NOW + 2 * DAY;
    assert_eq!(lib.keep_season(t, 1, "en-US", later), Ok(true));
    assert_eq!(lib.seasons_needed(g, "en-US", later), Ok(vec![]));
    assert!(lib.episodes_of(g).expect("episodes")[0].episode.is_some());
    assert_eq!(lib.keep_season(t, 2, "en-US", later), Ok(false), "none had");
    assert_eq!(lib.keep_season(t, 1, "fr-FR", later), Ok(false));
}

/// The library's own go last when the cache is past its size, whenever each was used: first
/// what no title there has, then the titles' stills, seasons' posters and portraits, then,
/// only for what they alone take past it, the posters, backdrops and logos of the titles
/// there and the collections shown. What a UI just had fetched stays.
#[test]
fn the_library_s_own_pictures_are_dropped_last() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("meta-evict-own");
    let mut lib = Library::open(&s.0).expect("open");
    let place = lib.place(Path::new("/m")).expect("place");
    add(&mut lib, place, "The Paper Boat (2011).mkv", 1);
    add(&mut lib, place, "Quiet Meadow (2004).mkv", 2);
    let gone = add(&mut lib, place, "Ten Lanterns (1999).mkv", 3);
    let collection = CollectionRecord {
        tmdb: 9001,
        name: "Boats and Meadows".into(),
        poster: pic("/cp.jpg", "w342"),
        backdrop: None,
    };
    for (i, task) in lib
        .groups_to_match(NOW, "en-US", 10)
        .expect("tasks")
        .into_iter()
        .enumerate()
    {
        let n = 501 + i as i64;
        let record = TitleRecord {
            poster: pic(&format!("/p{n}.jpg"), "w342"),
            backdrop: pic(&format!("/b{n}.jpg"), "w1920"),
            logo: pic(&format!("/l{n}.png"), "w500"),
            cast: vec![(
                n,
                format!("Actor {n}"),
                None,
                pic(&format!("/a{n}.jpg"), "w185"),
            )],
            collection: (n < 503).then(|| collection.clone()),
            ..film_record(n)
        };
        let t = lib
            .put_title(TitleKind::Film, &record, "en-US", NOW)
            .expect("title");
        lib.set_matched(task.id, t, NOW).expect("matched");
    }
    // the third film's file left: its pictures are no title's there any more
    lib.set_missing(gone, NOW).expect("missing");
    let explore = named(&mut lib, "/explore.jpg", "w342");
    let fresh = named(&mut lib, "/fresh.jpg", "w342");
    // the library's never used since they came, Explore's a moment ago: 100 bytes each
    let all: Vec<(PictureId, String)> = lib
        .stmt("SELECT id, path FROM pictures ORDER BY id")
        .expect("stmt")
        .query(&[], |r| Ok((PictureId(r.int(0)?), r.text(1)?)))
        .expect("rows");
    for (id, path) in &all {
        let file = crate::pictures::file_name("x", path);
        let own = path.as_str() != "/explore.jpg" && !path.contains("503");
        let at = if own { NOW } else { NOW + DAY };
        lib.picture_fetched(*id, &file, 100, at).expect("fetched");
    }
    let now = NOW + 2 * DAY;
    lib.touch_picture(fresh, now - 60).expect("touch");
    let path = |id: &PictureId| {
        let found = all.iter().find(|(i, _)| i == id).expect("a picture");
        found.1.clone()
    };
    let drop_to = |lib: &mut Library, cap: u64| -> Vec<String> {
        let mut gone: Vec<String> = lib
            .evict_pictures(cap, now)
            .expect("evict")
            .iter()
            .map(|(id, _)| path(id))
            .collect();
        gone.sort();
        gone
    };
    assert_eq!(all.len(), 15, "{all:?}");
    // the title gone's four and Explore's first, though used last
    assert_eq!(
        drop_to(&mut lib, 1000),
        [
            "/a503.jpg",
            "/b503.jpg",
            "/explore.jpg",
            "/l503.png",
            "/p503.jpg"
        ]
    );
    // then the portraits
    assert_eq!(drop_to(&mut lib, 800), ["/a501.jpg", "/a502.jpg"]);
    // the library's seven fit 700: only the one a UI just had is past it, and stays
    assert_eq!(drop_to(&mut lib, 700), Vec::<String>::new());
    assert!(
        lib.picture(fresh)
            .expect("row")
            .expect("there")
            .file
            .is_some()
    );
    // a cap under the library's own: only then do they go
    assert_eq!(drop_to(&mut lib, 500).len(), 2);
    // dropped for room, the library's aren't fetched again by themselves (no round fetches
    // and drops them without end); Explore's would be once a title there names it
    assert_eq!(lib.pictures_to_fetch(now, 50), Ok(vec![]));
    let row = |lib: &mut Library, id: PictureId| -> Option<i64> {
        lib.stmt("SELECT fetched FROM pictures WHERE id = ?1")
            .expect("stmt")
            .query_one(&[Value::Int(id.0)], |r| r.opt_int(0))
            .expect("row")
            .flatten()
    };
    assert_eq!(row(&mut lib, explore), None);
}

/// What the kept pictures' reader is given: the posters, the backdrops, the logos, the rest,
/// each the used last first; nothing of a title whose files left, nor of Explore's; and the
/// pictures a title just matched lacks, one had and dropped among them.
#[test]
fn the_library_s_own_pictures_kept_in_order_and_those_a_title_lacks() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("meta-own-kept");
    let mut lib = Library::open(&s.0).expect("open");
    let place = lib.place(Path::new("/m")).expect("place");
    add(&mut lib, place, "The Paper Boat (2011).mkv", 1);
    add(&mut lib, place, "Quiet Meadow (2004).mkv", 2);
    assert_eq!(lib.groups_never_tried(10), Ok(2));
    assert_eq!(lib.groups_never_tried(1), Ok(1), "counted that far");
    // an Explore list's poster, had and dropped for room, then the film's own
    let poster = named(&mut lib, "/p501.jpg", "w342");
    lib.picture_fetched(poster, "aa/aa00000000000001", 10, NOW)
        .expect("fetched");
    assert_eq!(lib.evict_pictures(0, NOW + DAY).map(|v| v.len()), Ok(1));
    let mut titles = Vec::new();
    for (i, task) in lib
        .groups_to_match(NOW, "en-US", 10)
        .expect("tasks")
        .into_iter()
        .enumerate()
    {
        let n = 501 + i as i64;
        let record = TitleRecord {
            poster: pic(&format!("/p{n}.jpg"), "w342"),
            backdrop: pic(&format!("/b{n}.jpg"), "w1920"),
            logo: pic(&format!("/l{n}.png"), "w500"),
            cast: vec![(1, "Ada Marlow".into(), None, pic("/a.jpg", "w185"))],
            ..film_record(n)
        };
        let t = lib
            .put_title(TitleKind::Film, &record, "en-US", NOW)
            .expect("title");
        lib.set_matched(task.id, t, NOW).expect("matched");
        titles.push(t);
    }
    assert_eq!(lib.groups_never_tried(10), Ok(0));
    let lacks = |lib: &mut Library, t: i64| -> Vec<String> {
        lib.title_pictures_missing(t)
            .expect("missing")
            .into_iter()
            .map(|p| p.path)
            .collect()
    };
    assert_eq!(
        lacks(&mut lib, titles[0]),
        ["/p501.jpg", "/b501.jpg", "/l501.png"]
    );
    assert_eq!(lacks(&mut lib, 999), Vec::<String>::new());
    let mut names = std::collections::HashMap::new();
    for (i, path) in [
        "/a.jpg",
        "/l501.png",
        "/b501.jpg",
        "/p501.jpg",
        "/p502.jpg",
        "/b502.jpg",
    ]
    .into_iter()
    .enumerate()
    {
        let id = lib
            .stmt("SELECT id FROM pictures WHERE path = ?1")
            .expect("stmt")
            .query_one(&[Value::Text(path)], |r| r.int(0))
            .expect("row")
            .expect("there");
        let file = crate::pictures::file_name("x", path);
        lib.picture_fetched(PictureId(id), &file, 10 + i as u64, NOW + i as i64)
            .expect("fetched");
        names.insert(file, path);
    }
    let explore = named(&mut lib, "/explore.jpg", "w342");
    lib.picture_fetched(explore, "ee/ee00000000000001", 5, NOW + 50)
        .expect("fetched");
    let kept: Vec<(&str, Which, u64)> = lib
        .own_pictures_kept()
        .expect("kept")
        .iter()
        .map(|p| (names[&p.file], p.which, p.bytes))
        .collect();
    assert_eq!(
        kept,
        [
            ("/p502.jpg", Which::Poster, 14),
            ("/p501.jpg", Which::Poster, 13),
            ("/b502.jpg", Which::Backdrop, 15),
            ("/b501.jpg", Which::Backdrop, 12),
            ("/l501.png", Which::Logo, 11),
            ("/a.jpg", Which::Other, 10),
        ]
    );
    assert_eq!(lacks(&mut lib, titles[0]), Vec::<String>::new());
    assert_eq!(lacks(&mut lib, titles[1]), ["/l502.png"]);
}
