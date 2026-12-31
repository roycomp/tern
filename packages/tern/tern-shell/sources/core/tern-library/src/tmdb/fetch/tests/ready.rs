// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What a title needs to be shown in full is on the box before anyone asks for it: one round
//! over a made-up library, no UI there, leaves every title with its details, its ratings and
//! its three pictures.

use super::*;
use crate::mdblist::Key;

const FILMS: [&str; 14] = [
    "Amber", "Birch", "Cedar", "Dune", "Ember", "Fern", "Grove", "Heath", "Inlet", "Juniper",
    "Knoll", "Larch", "Marsh", "Nettle",
];
const SHOWS: [&str; 2] = ["Osier", "Pine"];

/// TMDB's answers for the titles "Ready <word>": films from 930001, shows from 940001.
pub(super) fn answer(t: &str) -> Option<String> {
    let title = |id: usize, word: &str, film: bool| {
        let (name, date) = if film {
            ("title", "release_date")
        } else {
            ("name", "first_air_date")
        };
        format!(
            r#"{{"id":{id},"{name}":"Ready {word}","{date}":"2001-03-04","popularity":20,
                "overview":"About {word}.","poster_path":"/p{id}.jpg",
                "backdrop_path":"/b{id}.jpg","images":{{"posters":[],"backdrops":[],
                "logos":[{{"file_path":"/l{id}.png","iso_639_1":"en"}}]}}}}"#
        )
    };
    for (words, kind, base) in [(&FILMS[..], "movie", 930_001), (&SHOWS[..], "tv", 940_001)] {
        for (i, word) in words.iter().enumerate() {
            let id = base + i;
            let whole = title(id, word, kind == "movie");
            if t.starts_with(&format!("/3/search/{kind}?query=Ready%20{word}")) {
                return Some(format!(r#"{{"results":[{whole}]}}"#));
            }
            if t.starts_with(&format!("/3/{kind}/{id}?")) {
                return Some(whole);
            }
            if t.starts_with(&format!("/3/{kind}/{id}/season/1?")) {
                return Some(
                    r#"{"season_number":1,"episodes":[{"episode_number":1,"name":"One"}]}"#.into(),
                );
            }
        }
    }
    None
}

#[test]
fn a_round_without_a_ui_leaves_every_title_ready() {
    if no_sqlite() {
        return;
    }
    assert!(FILMS.len() > FEW_NEW, "past what is taken as new arrivals");
    let names: Vec<String> = FILMS
        .iter()
        .map(|w| format!("Ready {w} (2001).mkv"))
        .chain(
            SHOWS
                .iter()
                .map(|w| format!("Ready {w}/Season 1/Ready {w} S01E01.mkv")),
        )
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut w = world("ready", &names);
    w.mdb = Mdb::new(Key::parse("invented-mdb-KEY"));
    let mut ctl = FakeControl::new(w.clock.clone());
    assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
    let films = w.lib.list(Kind::Films, Order::Title, 100).expect("films");
    let shows = w.lib.show_list(Order::Title, 100).expect("shows");
    let titles: Vec<store::meta::TitleMeta> = films
        .into_iter()
        .filter_map(|i| i.title)
        .chain(shows.into_iter().filter_map(|s| s.title))
        .collect();
    assert_eq!(titles.len(), FILMS.len() + SHOWS.len());
    for t in titles {
        assert!(t.overview.is_some(), "{}", t.title);
        assert!(t.ratings.imdb.is_some(), "{}", t.title);
        for id in [t.poster, t.backdrop, t.logo] {
            let row = row(&mut w, id.expect("named"));
            let file = row.file.expect("in the cache");
            assert!(w.cache.read(&file).is_ok(), "{}", t.title);
        }
    }
    // all of it there: the next round asks nothing
    let asked = w.asked().len();
    assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
    assert_eq!(w.asked().len(), asked);
}
