// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's types turned into the API's and back (`tern_library` and
//! `tern_api::library`), under `api`'s rule: no catch-all arm over either side's enums.

use std::time::Duration;

use tern_api::library::{
    self as api, Item, ItemId, Kind, LibraryError, NotYet, PlaceInfo, PlaceSetting, Sort, Title,
    UserState,
};
use tern_library::recognise::{self, PlaceKind, Recognised};
use tern_library::store::{self, FileId, Order, PlaceId, PlaceSummary};

/// The API's id of a library file.
pub(crate) fn item_id(f: FileId) -> ItemId {
    ItemId(u64::try_from(f.0).unwrap_or(0))
}

/// The library's file of an API id; none for one no file can have.
pub(crate) fn file_id(i: ItemId) -> Option<FileId> {
    i64::try_from(i.0).ok().filter(|&n| n > 0).map(FileId)
}

pub(crate) fn place_id(p: PlaceId) -> api::PlaceId {
    api::PlaceId(u64::try_from(p.0).unwrap_or(0))
}

pub(crate) fn store_place(p: api::PlaceId) -> Option<PlaceId> {
    i64::try_from(p.0).ok().filter(|&n| n > 0).map(PlaceId)
}

pub(crate) fn kind(k: Kind) -> store::Kind {
    match k {
        Kind::Films => store::Kind::Films,
        Kind::Shows => store::Kind::Shows,
    }
}

pub(crate) fn api_kind(k: store::Kind) -> Kind {
    match k {
        store::Kind::Films => Kind::Films,
        store::Kind::Shows => Kind::Shows,
    }
}

/// The store's order for a sort, or what the sort waits for.
pub(crate) fn order(s: Sort) -> Result<Order, NotYet> {
    match s {
        Sort::Title => Ok(Order::Title),
        Sort::Year => Ok(Order::Year),
        Sort::DateAdded => Ok(Order::Added),
        Sort::Rating => Err(NotYet::Ratings),
        Sort::Runtime => Err(NotYet::Details),
    }
}

pub(crate) fn setting(s: PlaceSetting) -> PlaceKind {
    match s {
        PlaceSetting::Auto => PlaceKind::Auto,
        PlaceSetting::Films => PlaceKind::Films,
        PlaceSetting::Shows => PlaceKind::Shows,
    }
}

fn api_setting(k: PlaceKind) -> PlaceSetting {
    match k {
        PlaceKind::Auto => PlaceSetting::Auto,
        PlaceKind::Films => PlaceSetting::Films,
        PlaceKind::Shows => PlaceSetting::Shows,
    }
}

fn holds(k: PlaceKind) -> Option<Kind> {
    match k {
        PlaceKind::Auto => None,
        PlaceKind::Films => Some(Kind::Films),
        PlaceKind::Shows => Some(Kind::Shows),
    }
}

pub(crate) fn place(p: PlaceSummary) -> PlaceInfo {
    PlaceInfo {
        id: place_id(p.place.id),
        root: p.place.root,
        setting: api_setting(p.place.kind),
        holds: holds(p.detected),
        files: p.files,
    }
}

/// Why the store failed, for a UI.
pub(crate) fn error(e: &store::Error) -> LibraryError {
    match e {
        store::Error::Sqlite(e) => LibraryError::Store { code: e.code },
        store::Error::Refused { .. }
        | store::Error::NotOurs { .. }
        | store::Error::TooNew { .. } => LibraryError::NoLibrary,
    }
}

fn millis(ms: i64) -> Option<Duration> {
    u64::try_from(ms)
        .ok()
        .filter(|&m| m > 0)
        .map(Duration::from_millis)
}

fn date(d: recognise::Date) -> api::Date {
    api::Date {
        year: d.year,
        month: d.month,
        day: d.day,
    }
}

/// A library file as the API's item: what it was recognised as, the user's state, no artwork.
pub(crate) fn item(i: &store::Item) -> Item {
    let (title, year) = match &i.what {
        Recognised::Film(f) => (
            Title::Film {
                title: f.title.clone(),
                edition: f.edition.clone(),
                part: f.part,
            },
            f.year,
        ),
        Recognised::Episode(e) => (
            Title::Episode {
                show: e.show.clone(),
                season: e.season,
                episodes: e.episodes.clone(),
                hint: e.title_hint.clone(),
                aired: e.date.map(date),
            },
            e.year,
        ),
        Recognised::Unknown { name } => (Title::Unknown { name: name.clone() }, None),
    };
    let watched = i.state.watched;
    Item {
        id: item_id(i.file),
        title,
        year,
        state: UserState {
            resume: if watched {
                None
            } else {
                millis(i.state.position_ms)
            },
            duration: i.state.duration_ms.and_then(millis),
            watched,
        },
        artwork: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tern_library::recognise::{Episode, Film, Ids};

    fn stored(what: Recognised, position_ms: i64, watched: bool) -> store::Item {
        store::Item {
            file: FileId(7),
            path: PathBuf::from("/storage/videos/x.mkv"),
            size: 1,
            mtime_ns: 1,
            first_seen: 1,
            what,
            state: store::State {
                position_ms,
                duration_ms: Some(5_400_000),
                watched,
                last_played: Some(1),
                play_count: 1,
            },
        }
    }

    #[test]
    fn items_cross_with_their_title_and_state() {
        let film = stored(
            Recognised::Film(Film {
                title: "Ten Lanterns".into(),
                year: Some(1999),
                edition: Some("Director's Cut".into()),
                part: Some(2),
                ids: Ids::default(),
            }),
            600_000,
            false,
        );
        let i = item(&film);
        assert_eq!(i.id, ItemId(7));
        assert_eq!(i.year, Some(1999));
        assert_eq!(
            i.title,
            Title::Film {
                title: "Ten Lanterns".into(),
                edition: Some("Director's Cut".into()),
                part: Some(2)
            }
        );
        assert_eq!(i.state.resume, Some(Duration::from_secs(600)));
        assert_eq!(i.state.duration, Some(Duration::from_secs(5400)));
        assert_eq!(i.artwork, None);
        let ep = stored(
            Recognised::Episode(Episode {
                show: "Harbour Lights".into(),
                year: None,
                season: Some(1),
                episodes: vec![2, 3],
                title_hint: Some("Low Tide".into()),
                date: recognise::Date::from_iso("2021-03-14"),
                ids: Ids::default(),
            }),
            0,
            true,
        );
        let i = item(&ep);
        assert_eq!(i.kind(), api::ItemKind::Episode);
        assert_eq!(i.state.resume, None);
        assert!(i.state.watched);
        assert!(matches!(
            i.title,
            Title::Episode { ref episodes, aired: Some(api::Date { year: 2021, month: 3, day: 14 }), .. } if episodes == &[2, 3]
        ));
        let unknown = stored(Recognised::Unknown { name: "x".into() }, 0, false);
        assert_eq!(item(&unknown).kind(), api::ItemKind::Unknown);
        assert_eq!(file_id(ItemId(7)), Some(FileId(7)));
        assert_eq!(file_id(ItemId(0)), None);
        assert_eq!(file_id(ItemId(u64::MAX)), None);
    }

    #[test]
    fn sorts_and_settings() {
        assert_eq!(order(Sort::Title), Ok(Order::Title));
        assert_eq!(order(Sort::Year), Ok(Order::Year));
        assert_eq!(order(Sort::DateAdded), Ok(Order::Added));
        assert_eq!(order(Sort::Rating), Err(NotYet::Ratings));
        assert_eq!(order(Sort::Runtime), Err(NotYet::Details));
        for s in [PlaceSetting::Auto, PlaceSetting::Films, PlaceSetting::Shows] {
            assert_eq!(api_setting(setting(s)), s);
        }
        for k in [Kind::Films, Kind::Shows] {
            assert_eq!(api_kind(kind(k)), k);
        }
    }
}
