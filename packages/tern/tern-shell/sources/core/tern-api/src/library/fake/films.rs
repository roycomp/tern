// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The fake library's versions and collections (`crate::library`'s comment, "Versions and
//! collections"), answered by the core's rules: a film's files of one TMDB id are one film
//! (its version played last standing for it, else the first), with its versions listed when
//! it has two or more; a collection with two or more of its films in the library takes their
//! place in the rows and lists of films; the films in progress stay films.
//!
//! The default fake has one file per film and no collection, so it answers as before;
//! [`FakeLibrary::add_versions_and_collections`] adds (made up, as everything here):
//! "Lantern Bay" (2012) in two versions, the plain one and an "Extended" one in progress;
//! "The Loft Trilogy" ([`LOFT`], its entry [`loft_item`]) with two of its three films in the
//! library, "Loft" (2008, watched) and "Loft Returns" (2011); and "Harbour Dawn" (2015), the
//! only film of "The Harbour Saga" in the library ([`HARBOUR_SAGA`]: not shown, the film is).

use std::path::Path;
use std::time::Duration;

use super::{Entry, FakeLibrary, about, art};
use crate::library::{
    Collection, Details, Item, ItemId, ItemKind, Kind, MatchState, Title, UserState, Version,
};

/// "The Loft Trilogy"'s TMDB id: two of its three films in the library (shown).
pub const LOFT: u64 = 900_900;
/// "The Harbour Saga"'s TMDB id: one of its two films in the library (not shown).
pub const HARBOUR_SAGA: u64 = 900_901;
/// "Lantern Bay"'s TMDB id: two versions.
pub const LANTERN_BAY: u64 = 900_201;

/// "The Loft Trilogy"'s entry in the rows and lists.
pub fn loft_item() -> ItemId {
    ItemId(1101)
}

/// A collection of the fake library.
#[derive(Clone, Debug)]
pub(super) struct FakeCollection {
    item: ItemId,
    tmdb: u64,
    name: &'static str,
    overview: &'static str,
    parts: u32,
    artwork: (u64, u64, Option<u64>),
    /// Its films' TMDB ids, in release order (some not in the library).
    films: &'static [u64],
}

const COLLECTIONS: [FakeCollection; 2] = [
    FakeCollection {
        item: ItemId(1101),
        tmdb: LOFT,
        name: "The Loft Trilogy",
        overview: "Three summers in one attic room, years apart.",
        parts: 3,
        artwork: (99, 100, Some(101)),
        films: &[900_211, 900_212, 900_213],
    },
    FakeCollection {
        item: ItemId(1102),
        tmdb: HARBOUR_SAGA,
        name: "The Harbour Saga",
        overview: "A port town, before and after the storm.",
        parts: 2,
        artwork: (97, 98, None),
        films: &[900_221, 900_222],
    },
];

/// A made-up file of these films: its path, title, edition, year, TMDB id, pictures,
/// minutes, its resume point and whether it is watched.
type Made = (
    &'static str,
    &'static str,
    Option<&'static str>,
    u16,
    u64,
    (u64, u64),
    u64,
    Option<u64>,
    bool,
);

const FILMS: [Made; 5] = [
    (
        "films/Lantern Bay (2012).mkv",
        "Lantern Bay",
        None,
        2012,
        LANTERN_BAY,
        (91, 92),
        104,
        None,
        false,
    ),
    (
        "films/Lantern Bay (2012) - Extended.mkv",
        "Lantern Bay",
        Some("Extended"),
        2012,
        LANTERN_BAY,
        (91, 92),
        131,
        Some(30),
        false,
    ),
    (
        "films/Loft (2008).mkv",
        "Loft",
        None,
        2008,
        900_211,
        (93, 94),
        96,
        None,
        true,
    ),
    (
        "films/Loft Returns (2011).mkv",
        "Loft Returns",
        None,
        2011,
        900_212,
        (95, 96),
        101,
        None,
        false,
    ),
    (
        "films/Harbour Dawn (2015).mkv",
        "Harbour Dawn",
        None,
        2015,
        900_221,
        (97, 98),
        110,
        None,
        false,
    ),
];

/// A matched film's TMDB id.
fn tmdb_of(e: &Entry) -> Option<u64> {
    (e.item.kind() == ItemKind::Film && e.item.matched == MatchState::Matched)
        .then(|| e.item.details.as_deref()?.tmdb_id)
        .flatten()
}

/// A version's order: the plain (or theatrical) one first, then by edition, then by id.
fn version_key(e: &Entry) -> (bool, Option<String>, u64) {
    let edition = match &e.item.title {
        Title::Film { edition, .. } => edition
            .clone()
            .filter(|ed| !ed.eq_ignore_ascii_case("theatrical")),
        Title::Episode { .. } | Title::Show { .. } | Title::Unknown { .. } => None,
    };
    (
        edition.is_some(),
        edition.map(|e| e.to_lowercase()),
        e.item.id.0,
    )
}

/// A file's name without its folders and extension.
fn bare(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl FakeLibrary {
    /// Adds the films of the module's comment: two versions of one film, a collection with
    /// two of its films in the library and one with one.
    pub fn add_versions_and_collections(&mut self) {
        if !self.collections.is_empty() {
            return;
        }
        let min = |m: u64| Duration::from_secs(m * 60);
        for (rel, title, edition, year, tmdb, (poster, backdrop), minutes, resume, watched) in FILMS
        {
            let id = ItemId(self.entries.len() as u64 + 1);
            let played = if resume.is_some() || watched {
                self.plays += 1;
                self.plays
            } else {
                0
            };
            let item = Item {
                id,
                title: Title::Film {
                    title: title.to_string(),
                    edition: edition.map(str::to_string),
                    part: None,
                },
                year: Some(year),
                state: UserState {
                    resume: resume.map(min),
                    duration: (resume.is_some() || watched).then_some(min(minutes)),
                    watched,
                },
                artwork: art(poster, backdrop, None, None),
                show: None,
                matched: MatchState::Matched,
                details: Some(Box::new(Details {
                    tmdb_id: Some(tmdb),
                    ratings: super::ratings_of(tmdb),
                    ..about(
                        title,
                        year,
                        "Made up for the fake library's versions and collections.",
                        minutes,
                        &["Drama"],
                    )
                })),
                show_details: None,
            };
            self.entries.push(Entry {
                item,
                kind: Kind::Films,
                path: Path::new("/storage/network").join(rel),
                added: id.0,
                played,
            });
        }
        self.collections = COLLECTIONS.to_vec();
        if let Some(p) = self.places.first_mut() {
            p.files += FILMS.len() as u64;
        }
    }

    /// The collection a film is of, when it is shown (two or more of its films there).
    fn shown_of(&self, tmdb: u64) -> Option<&FakeCollection> {
        let c = self.collections.iter().find(|c| c.films.contains(&tmdb))?;
        let there = c
            .films
            .iter()
            .filter(|f| self.of_kind(Kind::Films).any(|e| tmdb_of(e) == Some(**f)))
            .count();
        (there >= 2).then_some(c)
    }

    /// A shown collection by its entry's item.
    pub(super) fn shown_collection(&self, id: ItemId) -> Option<&FakeCollection> {
        let c = self.collections.iter().find(|c| c.item == id)?;
        c.films
            .iter()
            .find_map(|f| self.shown_of(*f))
            .filter(|s| s.item == id)
    }

    /// A film's files in the order of its versions.
    fn versions_of(&self, tmdb: u64) -> Vec<&Entry> {
        let mut v: Vec<&Entry> = self
            .of_kind(Kind::Films)
            .filter(|e| tmdb_of(e) == Some(tmdb))
            .collect();
        v.sort_by_key(|e| version_key(e));
        v
    }

    /// The version that stands for a film: the one played last, else the first.
    fn stands(&self, tmdb: u64) -> Option<&Entry> {
        let v = self.versions_of(tmdb);
        v.iter()
            .filter(|e| e.played > 0)
            .max_by_key(|e| e.played)
            .copied()
            .or_else(|| v.first().copied())
    }

    /// A film's item as the core gives it: with its versions (two or more) and its shown
    /// collection's entry.
    pub(super) fn film_item(&self, e: &Entry) -> Item {
        let mut item = e.item.clone();
        let Some(tmdb) = tmdb_of(e) else {
            return item;
        };
        let versions = self.versions_of(tmdb);
        let collection = self.shown_of(tmdb).map(|c| c.item);
        if let Some(d) = item.details.as_mut() {
            if versions.len() >= 2 {
                d.versions = versions
                    .iter()
                    .map(|v| {
                        let edition = match &v.item.title {
                            Title::Film { edition, .. } => edition.clone(),
                            Title::Episode { .. } | Title::Show { .. } | Title::Unknown { .. } => {
                                None
                            }
                        };
                        Version {
                            item: v.item.id,
                            label: edition.clone().unwrap_or_else(|| bare(&v.path)),
                            edition,
                            tags: Vec::new(),
                            runtime: v.item.state.duration,
                            state: v.item.state,
                        }
                    })
                    .collect();
            }
            d.in_collection = collection;
        }
        item
    }

    /// A shown collection's entry; with `members`, its films in the library in release
    /// order (each as a row gives a film).
    pub(super) fn collection_item(&self, c: &FakeCollection, members: bool) -> Item {
        let films: Vec<&Entry> = c.films.iter().filter_map(|f| self.stands(*f)).collect();
        let mut genres: Vec<String> = Vec::new();
        for g in films
            .iter()
            .filter_map(|e| e.item.details.as_deref())
            .flat_map(|d| d.genres.iter())
        {
            if !genres.contains(g) {
                genres.push(g.clone());
            }
        }
        let (poster, backdrop, logo) = c.artwork;
        Item {
            id: c.item,
            title: Title::Film {
                title: c.name.to_string(),
                edition: None,
                part: None,
            },
            year: None,
            state: UserState::default(),
            artwork: art(poster, backdrop, logo, None),
            show: None,
            matched: MatchState::Matched,
            details: Some(Box::new(Details {
                title: c.name.to_string(),
                overview: Some(c.overview.to_string()),
                genres,
                collection: Some(Box::new(Collection {
                    tmdb_id: c.tmdb,
                    name: c.name.to_string(),
                    overview: Some(c.overview.to_string()),
                    films: u32::try_from(films.len()).unwrap_or(u32::MAX),
                    parts: Some(c.parts),
                    members: if members {
                        films.iter().map(|e| self.film_item(e)).collect()
                    } else {
                        Vec::new()
                    },
                })),
                ..Details::default()
            })),
            show_details: None,
        }
    }

    /// The film a collection's entry plays: its film played last while not watched, else its
    /// first not watched, else its first.
    pub(super) fn collection_pick(&self, c: &FakeCollection) -> Option<ItemId> {
        let films: Vec<&Entry> = c.films.iter().filter_map(|f| self.stands(*f)).collect();
        films
            .iter()
            .filter(|e| e.played > 0)
            .max_by_key(|e| e.played)
            .filter(|e| !e.item.state.watched)
            .or_else(|| films.iter().find(|e| !e.item.state.watched))
            .or_else(|| films.first())
            .map(|e| e.item.id)
    }

    /// Films in a row's or a list's order as the row shows them: each film once (its version
    /// that stands for it), a shown collection in its films' place once; `by_name`, put in
    /// order by name (a collection's own), the order among equals kept.
    pub(super) fn shelf(&self, picked: Vec<&Entry>, by_name: bool) -> Vec<Item> {
        let mut seen: Vec<u64> = Vec::new();
        let mut out: Vec<Item> = Vec::new();
        for e in picked {
            let Some(tmdb) = tmdb_of(e) else {
                out.push(self.film_item(e));
                continue;
            };
            if let Some(c) = self.shown_of(tmdb) {
                if !seen.contains(&c.tmdb) {
                    seen.push(c.tmdb);
                    out.push(self.collection_item(c, false));
                }
                continue;
            }
            if seen.contains(&tmdb) {
                continue;
            }
            seen.push(tmdb);
            if let Some(stands) = self.stands(tmdb) {
                out.push(self.film_item(stands));
            }
        }
        if by_name {
            let name = |i: &Item| match &i.title {
                Title::Film { title, .. } => title.to_lowercase(),
                Title::Episode { show, .. } => show.to_lowercase(),
                Title::Show { name, .. } | Title::Unknown { name } => name.to_lowercase(),
            };
            out.sort_by_key(name);
        }
        out
    }

    /// The films in progress (a film's when its version played last is started and not
    /// finished), never their collection.
    pub(super) fn films_in_progress(&self, picked: Vec<&Entry>) -> Vec<Item> {
        picked
            .into_iter()
            .filter(|e| {
                tmdb_of(e).is_none_or(|t| self.stands(t).map(|s| s.item.id) == Some(e.item.id))
            })
            .map(|e| self.film_item(e))
            .collect()
    }

    /// A search's films (items of the library, in its order) as the core answers them:
    /// each film once, a shown collection in its films' place.
    pub(super) fn found(&self, items: Vec<Item>) -> Vec<Item> {
        let mut out = Vec::new();
        let mut films: Vec<&Entry> = Vec::new();
        let flush = |films: &mut Vec<&Entry>, out: &mut Vec<Item>| {
            out.extend(self.shelf(std::mem::take(films), false));
        };
        for i in items {
            match self.entry(i.id) {
                Some(e) if e.kind == Kind::Films => films.push(e),
                _ => {
                    flush(&mut films, &mut out);
                    out.push(i);
                }
            }
        }
        flush(&mut films, &mut out);
        // a film once even across a show between its hits
        let mut seen = Vec::new();
        out.retain(|i| {
            let new = !seen.contains(&i.id);
            seen.push(i.id);
            new
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CoreEvent;
    use crate::library::{
        LibraryEvent, LibraryRequest, QueryId, Row, SearchEntry, SearchQuery, Sort, TmdbSearch,
    };
    use crate::playback::fake::FakeSessions;

    fn ask(lib: &mut FakeLibrary, r: LibraryRequest) -> Vec<LibraryEvent> {
        lib.request(&r, &mut FakeSessions::new())
            .into_iter()
            .filter_map(|e| match e {
                CoreEvent::Library(e) => Some(e),
                _ => None,
            })
            .collect()
    }

    fn row(lib: &mut FakeLibrary, row: Row) -> Vec<Item> {
        let r = LibraryRequest::Row {
            id: QueryId(1),
            row,
            kind: Kind::Films,
            limit: 50,
        };
        match ask(lib, r).as_slice() {
            [LibraryEvent::Row { items: Ok(i), .. }] => i.clone(),
            other => panic!("{other:?}"),
        }
    }

    fn name(i: &Item) -> String {
        match &i.title {
            Title::Film { title, .. } => title.clone(),
            Title::Episode { .. } | Title::Show { .. } | Title::Unknown { .. } => "?".into(),
        }
    }

    #[test]
    fn the_default_fake_has_no_versions_and_no_collections() {
        let mut lib = FakeLibrary::new();
        let recent = row(&mut lib, Row::RecentlyAdded);
        assert_eq!(recent.len(), 5);
        assert!(recent.iter().all(|i| i.versions().is_empty()));
        assert!(recent.iter().all(|i| i.collection().is_none()));
        assert!(
            recent
                .iter()
                .filter_map(|i| i.details.as_deref())
                .all(|d| d.in_collection.is_none())
        );
    }

    #[test]
    fn versions_and_collections_as_the_core_answers_them() {
        let mut lib = FakeLibrary::new();
        lib.add_versions_and_collections();
        lib.add_versions_and_collections();
        let recent = row(&mut lib, Row::RecentlyAdded);
        let names: Vec<String> = recent.iter().map(name).collect();
        assert_eq!(
            names,
            [
                "Harbour Dawn",
                "The Loft Trilogy",
                "Lantern Bay",
                "?",
                "Orbit Station 2049",
                "Paper Boat",
                "Quiet Meadow",
                "Ten Lanterns",
            ]
        );
        // two versions: the extended one, in progress and played last, stands for the film
        let bay = &recent[2];
        let labels: Vec<(&str, Option<&str>)> = bay
            .versions()
            .iter()
            .map(|v| (v.label.as_str(), v.edition.as_deref()))
            .collect();
        assert_eq!(
            labels,
            [("Lantern Bay (2012)", None), ("Extended", Some("Extended"))]
        );
        assert_eq!(bay.id, bay.versions()[1].item);
        assert_eq!(bay.state.resume, Some(Duration::from_secs(30 * 60)));
        assert_eq!(bay.versions()[0].state.resume, None);
        // the collection's entry: no members in a row
        let loft = &recent[1];
        assert_eq!(loft.id, loft_item());
        let c = loft.collection().expect("a collection");
        assert_eq!((c.tmdb_id, c.films, c.parts), (LOFT, 2, Some(3)));
        assert!(c.members.is_empty());
        // one film on the box: the film itself
        assert!(recent[0].collection().is_none());
        assert_eq!(
            recent[0].details.as_deref().and_then(|d| d.in_collection),
            None
        );
        // the films in progress: the version, never a collection
        let resume = row(&mut lib, Row::Resume);
        assert_eq!(
            resume.iter().map(name).collect::<Vec<_>>()[0],
            "Lantern Bay"
        );
        assert_eq!(resume[0].id, bay.id);
        // the entry's details: its films in release order, each naming it
        let details = ask(
            &mut lib,
            LibraryRequest::Details {
                id: QueryId(2),
                item: loft_item(),
            },
        );
        let [
            LibraryEvent::Details {
                details: Ok(entry), ..
            },
        ] = details.as_slice()
        else {
            panic!("{details:?}");
        };
        let members = &entry.collection().expect("a collection").members;
        assert_eq!(
            members.iter().map(name).collect::<Vec<_>>(),
            ["Loft", "Loft Returns"]
        );
        assert!(
            members
                .iter()
                .all(|m| m.details.as_deref().and_then(|d| d.in_collection) == Some(loft_item()))
        );
        // the list by title: the collection at its own name, each film once
        let all = ask(
            &mut lib,
            LibraryRequest::All {
                id: QueryId(3),
                kind: Kind::Films,
                sort: Sort::Title,
            },
        );
        let [LibraryEvent::All { list: Ok(list), .. }] = all.as_slice() else {
            panic!("{all:?}");
        };
        let names: Vec<String> = list.items.iter().map(name).collect();
        assert_eq!(names.iter().filter(|n| *n == "Lantern Bay").count(), 1);
        assert_eq!(names.last().map(String::as_str), Some("The Loft Trilogy"));
        // a search for a film of it finds the collection
        let found = ask(
            &mut lib,
            LibraryRequest::Search {
                id: QueryId(4),
                query: SearchQuery::from("loft"),
            },
        );
        let Some(LibraryEvent::Search {
            results: Ok(results),
            ..
        }) = found.first()
        else {
            panic!("{found:?}");
        };
        assert_eq!(results.tmdb, TmdbSearch::Pending);
        let local: Vec<ItemId> = results
            .entries
            .iter()
            .filter_map(|e| match e {
                SearchEntry::Local(i) => Some(i.id),
                SearchEntry::Remote(_) => None,
            })
            .collect();
        assert_eq!(local, [loft_item()]);
    }

    #[test]
    fn a_collection_plays_its_film_and_a_version_played_stands_for_the_film() {
        let mut lib = FakeLibrary::new();
        lib.add_versions_and_collections();
        let mut sessions = FakeSessions::new();
        let session = crate::playback::SessionId(5);
        let out = lib.request(
            &LibraryRequest::Play {
                session,
                item: loft_item(),
            },
            &mut sessions,
        );
        // "Loft" is watched: its next film plays
        let playing = out.iter().find_map(|e| match e {
            CoreEvent::Library(LibraryEvent::Playing { item, .. }) => Some(name(item)),
            _ => None,
        });
        assert_eq!(playing.as_deref(), Some("Loft Returns"));
        // the plain version of "Lantern Bay" played: it stands for the film
        let plain = row(&mut lib, Row::RecentlyAdded)
            .into_iter()
            .find(|i| name(i) == "Lantern Bay")
            .map(|i| i.versions()[0].item)
            .expect("the film");
        let mut core = crate::fake::FakeCore::new();
        core.library_mut().add_versions_and_collections();
        core.send(
            LibraryRequest::Play {
                session: crate::playback::SessionId(6),
                item: plain,
            }
            .into(),
        );
        core.take_ready();
        core.started();
        let told = core.advance(Duration::from_secs(600));
        assert!(told.iter().any(|e| matches!(
            e,
            CoreEvent::Library(LibraryEvent::ListChanged { kind: Kind::Films })
        )));
        let lib = core.library_mut();
        let bay = row(lib, Row::RecentlyAdded)
            .into_iter()
            .find(|i| name(i) == "Lantern Bay")
            .expect("the film");
        assert_eq!(bay.id, plain);
        assert!(bay.state.resume.is_some());
        // the extended one keeps its own resume point
        assert_eq!(
            bay.versions()[1].state.resume,
            Some(Duration::from_secs(30 * 60))
        );
    }
}
