// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's types turned into the API's and back (`tern_library` and
//! `tern_api::library`), under `api`'s rule: no catch-all arm over either side's enums.

use std::time::Duration;

use tern_api::library::{
    self as api, Artwork, CastMember, Details, Item, ItemId, Kind, LibraryError, MatchState,
    PlaceInfo, PlaceSetting, ShowId, Sort, Title, UserState,
};
use tern_core::prefs::RatingSource;
use tern_library::explore;
use tern_library::recognise::{self, PlaceKind, Recognised};
use tern_library::store::meta::{self, GroupId, MatchCode, ShowEntry, TitleKind, TitleMeta};
use tern_library::store::ratings::{ExploreRow, InLibrary, RatingsRecord, ScoreRecord};
use tern_library::store::repair::{Health, MarksLost, Repair};
use tern_library::store::{self, FileId, Order, PlaceId, PlaceSummary};

/// A show's item id: this bit and its group's id (a file's id never has it).
const SHOW_BIT: u64 = 1 << 62;

/// A collection's entry's item id: this bit and the collection's TMDB id (a file's or a
/// show's id never has it).
const COLLECTION_BIT: u64 = 1 << 61;

/// The API's id of a library file.
pub(crate) fn item_id(f: FileId) -> ItemId {
    ItemId(u64::try_from(f.0).unwrap_or(0))
}

/// The library's file of an API id; none for one no file can have (a show's among them).
pub(crate) fn file_id(i: ItemId) -> Option<FileId> {
    i64::try_from(i.0)
        .ok()
        .filter(|&n| n > 0 && i.0 & (SHOW_BIT | COLLECTION_BIT) == 0)
        .map(FileId)
}

/// The item id of a collection's entry.
pub(crate) fn collection_item_id(tmdb: i64) -> ItemId {
    ItemId(COLLECTION_BIT | u64::try_from(tmdb).unwrap_or(0))
}

/// The collection (its TMDB id) of a collection's entry's item id; none for any other.
pub(crate) fn collection_of_item(i: ItemId) -> Option<i64> {
    (i.0 & COLLECTION_BIT != 0 && i.0 & SHOW_BIT == 0)
        .then(|| i64::try_from(i.0 & !COLLECTION_BIT).ok())
        .flatten()
        .filter(|&n| n > 0)
}

/// An item a `Play` of looks up each time (it plays one of its titles: a show's next
/// episode, a collection's film), never kept as a file.
pub(crate) fn looked_up_each_time(i: ItemId) -> bool {
    show_of_item(i).is_some() || collection_of_item(i).is_some()
}

/// The API's id of a show (its group).
pub(crate) fn show_id(g: GroupId) -> ShowId {
    ShowId(u64::try_from(g.0).unwrap_or(0))
}

/// A show's group; none for an id no show can have.
pub(crate) fn group_of(s: ShowId) -> Option<GroupId> {
    i64::try_from(s.0)
        .ok()
        .filter(|&n| n > 0 && s.0 & SHOW_BIT == 0)
        .map(GroupId)
}

/// The item id of a show (its episodes as one).
pub(crate) fn show_item_id(g: GroupId) -> ItemId {
    ItemId(SHOW_BIT | u64::try_from(g.0).unwrap_or(0))
}

/// The show of a show's item id; none for any other.
pub(crate) fn show_of_item(i: ItemId) -> Option<GroupId> {
    (i.0 & SHOW_BIT != 0 && i.0 & COLLECTION_BIT == 0)
        .then(|| group_of(ShowId(i.0 & !SHOW_BIT)))
        .flatten()
}

/// Matching's counts for a UI, with what it does now.
pub(crate) fn match_progress(
    t: &meta::MatchTally,
    activity: api::MatchActivity,
) -> api::MatchProgress {
    let counts = |k: &meta::KindTally| api::MatchCounts {
        total: k.total,
        matched: k.matched,
        unmatched: k.unmatched,
        to_do: k.to_do,
    };
    api::MatchProgress {
        activity,
        films: counts(&t.films),
        shows: counts(&t.shows),
        pictures: t.pictures,
        picture_bytes: t.picture_bytes,
        pictures_to_fetch: t.pictures_to_fetch,
    }
}

pub(crate) fn picture_id(p: meta::PictureId) -> api::PictureId {
    api::PictureId(u64::try_from(p.0).unwrap_or(0))
}

pub(crate) fn store_picture(p: api::PictureId) -> Option<meta::PictureId> {
    i64::try_from(p.0)
        .ok()
        .filter(|&n| n > 0)
        .map(meta::PictureId)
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

/// The store's order for a sort (by rating, the worker first asks whether ratings came).
pub(crate) fn order(s: Sort) -> Order {
    match s {
        Sort::Title => Order::Title,
        Sort::Year => Order::Year,
        Sort::DateAdded => Order::Added,
        Sort::Rating => Order::Rating,
        Sort::Runtime => Order::Runtime,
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

/// What a check of the store found.
pub(crate) fn health(h: Health) -> api::StoreHealth {
    match h {
        Health::Sound => api::StoreHealth::Sound,
        Health::Damaged { marks } => api::StoreHealth::Damaged { marks },
    }
}

/// What a repair of it did.
pub(crate) fn repair(r: Repair) -> api::StoreRepair {
    api::StoreRepair {
        refetched: r.refetched,
        marks_lost: match r.marks_lost {
            MarksLost::Files(n) => api::MarksLost::Files(n),
            MarksLost::Some => api::MarksLost::Some,
            MarksLost::All => api::MarksLost::All,
            MarksLost::Anew => api::MarksLost::Anew,
        },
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

fn match_state(group: Option<(GroupId, MatchCode)>) -> MatchState {
    match group {
        None => MatchState::NotAsked,
        Some((_, MatchCode::Pending)) => MatchState::Pending,
        Some((_, MatchCode::Matched)) => MatchState::Matched,
        Some((_, MatchCode::Unmatched)) => MatchState::Unmatched,
    }
}

/// `YYYY-MM-DD` as the API's date.
fn iso_date(d: Option<&str>) -> Option<api::Date> {
    recognise::Date::from_iso(d?).map(date)
}

fn minutes(m: Option<u32>) -> Option<Duration> {
    m.filter(|&m| m > 0)
        .map(|m| Duration::from_secs(u64::from(m) * 60))
}

/// The episode a show in Continue waits for.
fn awaited(a: &store::rows::Awaited) -> api::Awaited {
    api::Awaited {
        season: a.season,
        episode: a.episode,
        name: a.name.clone(),
        date: date(a.date),
        at: a.at.and_then(|at| u64::try_from(at).ok()),
    }
}

// the API says how long an episode is waited for; the store does it
const _: () = assert!(api::AWAITED_LATE.as_secs() == store::rows::AWAITED_LATE as u64);

/// A title's details as TMDB gave them.
pub(crate) fn details(t: &TitleMeta) -> Details {
    Details {
        title: t.title.clone(),
        original_title: t.original_title.clone(),
        year: t.year,
        overview: t.overview.clone(),
        runtime: minutes(t.runtime),
        genres: t.genres.clone(),
        certification: t.certification.clone(),
        cast: t
            .cast
            .iter()
            .take(api::MAX_CAST)
            .map(|c| CastMember {
                name: c.name.clone(),
                character: c.character.clone(),
                profile: c.profile.map(picture_id),
            })
            .collect(),
        // a show's people of role 1 are its creators
        directors: match t.kind {
            TitleKind::Film => t.directors.iter().take(api::MAX_CREW).cloned().collect(),
            TitleKind::Show => Vec::new(),
        },
        writers: match t.kind {
            TitleKind::Film => t.writers.iter().take(api::MAX_CREW).cloned().collect(),
            TitleKind::Show => Vec::new(),
        },
        creators: match t.kind {
            TitleKind::Film => Vec::new(),
            TitleKind::Show => t.directors.clone(),
        },
        date: iso_date(t.date.as_deref()),
        tmdb_id: u64::try_from(t.tmdb).ok(),
        imdb_id: t.imdb.clone(),
        ratings: ratings(&t.ratings),
        seasons: None,
        last_year: None,
        versions: Vec::new(),
        collection: None,
        in_collection: None,
        logo: None,
        awaited: None,
    }
}

fn score(s: Option<ScoreRecord>) -> Option<api::Score> {
    s.map(|s| api::Score {
        value: s.value,
        votes: s.votes,
    })
}

/// A title's ratings as kept (MDBList's).
pub(crate) fn ratings(r: &RatingsRecord) -> api::Ratings {
    api::Ratings {
        imdb: score(r.imdb),
        rt_critics: score(r.rt_critics),
        rt_audience: score(r.rt_audience),
    }
}

pub(crate) fn rating_source(s: RatingSource) -> api::RatingSource {
    match s {
        RatingSource::Imdb => api::RatingSource::Imdb,
        RatingSource::RtCritics => api::RatingSource::RtCritics,
        RatingSource::RtAudience => api::RatingSource::RtAudience,
    }
}

pub(crate) fn window(w: api::Window) -> explore::Window {
    match w {
        api::Window::Week => explore::Window::Week,
        api::Window::Month => explore::Window::Month,
        api::Window::Year => explore::Window::Year,
        api::Window::AllTime => explore::Window::AllTime,
    }
}

fn api_window(w: explore::Window) -> api::Window {
    match w {
        explore::Window::Week => api::Window::Week,
        explore::Window::Month => api::Window::Month,
        explore::Window::Year => api::Window::Year,
        explore::Window::AllTime => api::Window::AllTime,
    }
}

/// A title's kind as the library's titles have it.
pub(crate) fn title_kind(k: Kind) -> meta::TitleKind {
    match k {
        Kind::Films => meta::TitleKind::Film,
        Kind::Shows => meta::TitleKind::Show,
    }
}

/// A UI's kind of a title's.
pub(crate) fn api_title_kind(k: meta::TitleKind) -> Kind {
    match k {
        meta::TitleKind::Film => Kind::Films,
        meta::TitleKind::Show => Kind::Shows,
    }
}

/// The list to fetch for a UI's, "Top rated" by the score the settings name.
pub(crate) fn explore_list(l: api::ExploreList, by: RatingSource) -> explore::List {
    let kind = title_kind(l.kind());
    match l.window() {
        None => explore::List::Popular(kind),
        Some(w) => explore::List::TopRated {
            kind,
            window: window(w),
            by,
        },
    }
}

/// A UI's list of a list fetched (whatever score it is by).
pub(crate) fn api_explore_list(l: explore::List) -> api::ExploreList {
    let kind = api_title_kind(l.kind());
    match l {
        explore::List::Popular(_) => api::ExploreList::popular(kind),
        explore::List::TopRated { window, .. } => {
            api::ExploreList::top_rated(kind, api_window(window))
        }
    }
}

/// The library's item a kept list's title is: a film's file's, a show's own.
fn in_library(i: InLibrary) -> ItemId {
    match i {
        InLibrary::Film(f) => item_id(f),
        InLibrary::Show(g) => show_item_id(g),
    }
}

/// A kept list's film or show (of `kind`, the list's) for a UI; none for an id that can't be
/// TMDB's.
pub(crate) fn explore_item(kind: meta::TitleKind, r: &ExploreRow) -> Option<api::ExploreItem> {
    Some(api::ExploreItem {
        kind: api_title_kind(kind),
        tmdb_id: u64::try_from(r.tmdb).ok()?,
        title: r.title.clone(),
        year: r.year,
        overview: r.overview.clone(),
        poster: r.poster.map(picture_id),
        backdrop: r.backdrop.map(picture_id),
        ratings: ratings(&r.ratings),
        rank: r.rank,
        in_library: r.in_library.map(in_library),
    })
}

fn artwork(t: &TitleMeta, still: Option<meta::PictureId>) -> Box<Artwork> {
    Box::new(Artwork {
        poster: t.poster.map(picture_id),
        backdrop: t.backdrop.map(picture_id),
        logo: t.logo.map(picture_id),
        still: still.map(picture_id),
    })
}

fn user_state(s: &store::State) -> UserState {
    UserState {
        resume: if s.watched {
            None
        } else {
            millis(s.position_ms)
        },
        duration: s.duration_ms.and_then(millis),
        watched: s.watched,
    }
}

/// A film's version for a UI.
fn version(v: &store::films::Version) -> api::Version {
    let state = user_state(&v.state);
    api::Version {
        item: item_id(v.file),
        label: v.label.clone(),
        edition: v.edition.clone(),
        tags: v.tags.iter().map(|t| (*t).to_string()).collect(),
        // as its file's probe read it, else as it played
        runtime: v.runtime_ms.and_then(millis).or(state.duration),
        state,
    }
}

/// A shown collection's entry for a UI (the API's comment, "Versions and collections"):
/// `members`, its films in release order (in the answer to `Details` only).
pub(crate) fn collection_item(c: &store::films::CollectionEntry, members: Vec<Item>) -> Item {
    Item {
        id: collection_item_id(c.tmdb),
        title: Title::Film {
            title: c.name.clone(),
            edition: None,
            part: None,
        },
        year: None,
        state: UserState::default(),
        artwork: Some(Box::new(Artwork {
            poster: c.poster.map(picture_id),
            backdrop: c.backdrop.map(picture_id),
            logo: c.logo.map(picture_id),
            still: None,
        })),
        show: None,
        matched: MatchState::Matched,
        details: Some(Box::new(Details {
            title: c.name.clone(),
            overview: c.overview.clone(),
            genres: c.genres.clone(),
            collection: Some(Box::new(api::Collection {
                tmdb_id: u64::try_from(c.tmdb).unwrap_or(0),
                name: c.name.clone(),
                overview: c.overview.clone(),
                films: c.films,
                parts: c.parts,
                members,
            })),
            ..Details::default()
        })),
        show_details: None,
    }
}

/// A row's or a list's entry of films for a UI.
pub(crate) fn entry(e: &store::films::Entry) -> Item {
    match e {
        store::films::Entry::Film(i) => item(i),
        store::films::Entry::Collection(c) => collection_item(c, Vec::new()),
    }
}

/// A library file as the API's item: what it was recognised as, the user's state, and once
/// matched its details and artwork (an episode's own and its show's).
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
    Item {
        id: item_id(i.file),
        title,
        year,
        state: user_state(&i.state),
        artwork: i
            .title
            .as_ref()
            .map(|t| artwork(t, i.episode.as_ref().and_then(|e| e.still))),
        show: match (&i.what, i.group) {
            (Recognised::Episode(_), Some((g, _))) => Some(show_id(g)),
            (Recognised::Episode(_) | Recognised::Film(_) | Recognised::Unknown { .. }, _) => None,
        },
        matched: match_state(i.group),
        details: match (&i.what, &i.title) {
            (Recognised::Film(_), Some(t)) => Some(Box::new(Details {
                versions: i.versions.iter().map(version).collect(),
                in_collection: i.collection.as_ref().map(|c| collection_item_id(c.tmdb)),
                ..details(t)
            })),
            (Recognised::Episode(e), Some(_)) => i.episode.as_ref().map(|ep| {
                Box::new(Details {
                    title: ep
                        .name
                        .clone()
                        .or_else(|| e.title_hint.clone())
                        .unwrap_or_default(),
                    overview: ep.overview.clone(),
                    runtime: minutes(ep.runtime),
                    date: iso_date(ep.date.as_deref()),
                    ..Details::default()
                })
            }),
            (Recognised::Film(_) | Recognised::Episode(_) | Recognised::Unknown { .. }, _) => None,
        },
        show_details: match (&i.what, &i.title) {
            (Recognised::Episode(_), Some(t)) => Some(Box::new(Details {
                awaited: i.awaited.as_deref().map(|a| Box::new(awaited(a))),
                ..details(t)
            })),
            (Recognised::Film(_) | Recognised::Episode(_) | Recognised::Unknown { .. }, _) => None,
        },
    }
}

/// A show on the box as one item: its name (TMDB's once matched), how many episodes in how
/// many seasons, its details and artwork. Its user state is none of its own (a UI opens the
/// show for its episodes').
pub(crate) fn show_item(s: &ShowEntry) -> Item {
    let t = s.title.as_ref();
    Item {
        id: show_item_id(s.group),
        title: Title::Show {
            name: t.map_or_else(|| s.name.clone(), |t| t.title.clone()),
            episodes: s.episodes,
            seasons: s.seasons,
        },
        year: t.and_then(|t| t.year).or(s.year),
        state: UserState::default(),
        artwork: t.map(|t| artwork(t, None)),
        show: Some(show_id(s.group)),
        matched: match_state(Some((s.group, s.state))),
        details: t.map(|t| Box::new(details(t))),
        show_details: None,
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
            group: None,
            title: None,
            episode: None,
            versions: Vec::new(),
            collection: None,
            awaited: None,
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
        // a show's id is never a file's, and back
        let show = show_item_id(GroupId(5));
        assert_eq!(file_id(show), None);
        assert_eq!(show_of_item(show), Some(GroupId(5)));
        assert_eq!(show_of_item(ItemId(5)), None);
        // a collection's entry: neither a file nor a show
        let entry = collection_item_id(900);
        assert_eq!(collection_of_item(entry), Some(900));
        assert_eq!((file_id(entry), show_of_item(entry)), (None, None));
        assert_eq!(collection_of_item(show), None);
        assert_eq!(collection_of_item(ItemId(7)), None);
        assert!(looked_up_each_time(entry) && looked_up_each_time(show));
        assert!(!looked_up_each_time(ItemId(7)));
        assert_eq!(group_of(show_id(GroupId(5))), Some(GroupId(5)));
        assert_eq!(group_of(ShowId(SHOW_BIT | 5)), None);
    }

    fn title_meta() -> TitleMeta {
        TitleMeta {
            id: 1,
            kind: meta::TitleKind::Show,
            tmdb: 701,
            imdb: Some("tt0000701".into()),
            title: "Harbour Lights".into(),
            original_title: None,
            year: Some(2019),
            date: Some("2019-01-15".into()),
            overview: Some("A keeper.".into()),
            runtime: Some(42),
            genres: vec!["Drama".into()],
            certification: Some("TV-14".into()),
            poster: Some(meta::PictureId(3)),
            backdrop: None,
            logo: Some(meta::PictureId(4)),
            cast: (0..25)
                .map(|i| meta::Credit {
                    name: format!("Actor {i}"),
                    character: None,
                    profile: (i == 0).then_some(meta::PictureId(9)),
                })
                .collect(),
            directors: vec!["Fen Hale".into()],
            writers: Vec::new(),
            ratings: RatingsRecord {
                imdb: Some(ScoreRecord {
                    value: 82,
                    votes: Some(5_000),
                }),
                rt_critics: None,
                rt_audience: Some(ScoreRecord {
                    value: 59,
                    votes: None,
                }),
            },
        }
    }

    #[test]
    fn matched_items_carry_details_and_artwork() {
        let mut ep = stored(
            Recognised::Episode(Episode {
                show: "harbour lights".into(),
                year: None,
                season: Some(1),
                episodes: vec![2],
                title_hint: None,
                date: None,
                ids: Ids::default(),
            }),
            0,
            false,
        );
        assert_eq!(item(&ep).matched, MatchState::NotAsked);
        ep.group = Some((GroupId(9), MatchCode::Pending));
        assert_eq!(item(&ep).matched, MatchState::Pending);
        assert_eq!(item(&ep).show, Some(ShowId(9)));
        ep.group = Some((GroupId(9), MatchCode::Matched));
        ep.title = Some(title_meta());
        ep.episode = Some(meta::EpisodeMeta {
            name: Some("Tide".into()),
            overview: None,
            date: Some("2019-01-22".into()),
            runtime: Some(44),
            still: Some(meta::PictureId(8)),
        });
        let i = item(&ep);
        assert_eq!(i.matched, MatchState::Matched);
        assert_eq!(
            i.artwork,
            Some(Box::new(Artwork {
                poster: Some(api::PictureId(3)),
                backdrop: None,
                logo: Some(api::PictureId(4)),
                still: Some(api::PictureId(8)),
            }))
        );
        let d = i.details.expect("the episode's");
        assert_eq!(
            (d.title.as_str(), d.runtime),
            ("Tide", Some(Duration::from_secs(44 * 60)))
        );
        assert_eq!(
            d.date,
            Some(api::Date {
                year: 2019,
                month: 1,
                day: 22
            })
        );
        let s = i.show_details.expect("the show's");
        assert_eq!(
            (s.title.as_str(), s.tmdb_id, s.cast.len()),
            ("Harbour Lights", Some(701), api::MAX_CAST)
        );
        assert_eq!(s.creators, ["Fen Hale"]);
        assert_eq!(
            (s.cast[0].profile, s.cast[1].profile),
            (Some(api::PictureId(9)), None)
        );
        assert!(s.directors.is_empty());
        // an episode's ratings are its show's
        let r = i_ratings(&item(&ep));
        assert_eq!(
            (
                r.imdb.map(|s| (s.value, s.votes)),
                r.rt_critics,
                r.rt_audience.map(|s| s.value)
            ),
            (Some((82, Some(5_000))), None, Some(59))
        );
        let show = show_item(&ShowEntry {
            group: GroupId(9),
            name: "harbour lights".into(),
            year: None,
            state: MatchCode::Matched,
            episodes: 3,
            seasons: 2,
            added: 1,
            title: Some(title_meta()),
        });
        assert_eq!(show.kind(), api::ItemKind::Show);
        assert_eq!(show.id, show_item_id(GroupId(9)));
        assert_eq!(
            show.title,
            Title::Show {
                name: "Harbour Lights".into(),
                episodes: 3,
                seasons: 2
            }
        );
        assert_eq!(show.year, Some(2019));
        assert_eq!(
            show.details.map(|d| d.certification),
            Some(Some("TV-14".into()))
        );
    }

    fn i_ratings(i: &Item) -> api::Ratings {
        i.ratings().copied().unwrap_or_default()
    }

    #[test]
    fn explore_s_lists_and_films_cross() {
        for k in [Kind::Films, Kind::Shows] {
            assert_eq!(api_title_kind(title_kind(k)), k);
            for w in api::Window::ALL {
                let a = api::ExploreList::top_rated(k, w);
                let l = explore_list(a, RatingSource::RtCritics);
                assert_eq!(api_explore_list(l), a);
                assert_eq!(l.kind(), title_kind(k));
                assert!(matches!(
                    l,
                    explore::List::TopRated {
                        by: RatingSource::RtCritics,
                        ..
                    }
                ));
            }
            let popular = api::ExploreList::popular(k);
            assert_eq!(
                api_explore_list(explore_list(popular, RatingSource::Imdb)),
                popular
            );
        }
        assert_eq!(
            explore_list(api::ExploreList::PopularShows, RatingSource::Imdb).key(),
            "shows/popular"
        );
        let row = ExploreRow {
            rank: 2,
            tmdb: 910_001,
            title: "Glass Harbour".into(),
            year: Some(2026),
            overview: None,
            poster: Some(meta::PictureId(7)),
            backdrop: None,
            ratings: RatingsRecord::default(),
            in_library: Some(InLibrary::Film(FileId(12))),
        };
        let film = meta::TitleKind::Film;
        let i = explore_item(film, &row).expect("an item");
        assert_eq!(
            (i.kind, i.tmdb_id, i.rank, i.in_library, i.poster),
            (
                Kind::Films,
                910_001,
                2,
                Some(item_id(FileId(12))),
                Some(api::PictureId(7))
            )
        );
        assert!(i.ratings.is_empty());
        // a show's: the show's item, as `All` of shows gives it
        let show = ExploreRow {
            in_library: Some(InLibrary::Show(GroupId(5))),
            ..row.clone()
        };
        let s = explore_item(meta::TitleKind::Show, &show).expect("an item");
        assert_eq!(s.kind, Kind::Shows);
        assert_eq!(s.in_library, Some(show_item_id(GroupId(5))));
        assert_eq!(s.in_library.and_then(show_of_item), Some(GroupId(5)));
        assert_eq!(explore_item(film, &ExploreRow { tmdb: -1, ..row }), None);
        for s in [
            RatingSource::Imdb,
            RatingSource::RtCritics,
            RatingSource::RtAudience,
        ] {
            assert_eq!(format!("{:?}", rating_source(s)), format!("{s:?}"));
        }
    }

    #[test]
    fn sorts_and_settings() {
        assert_eq!(order(Sort::Title), Order::Title);
        assert_eq!(order(Sort::Year), Order::Year);
        assert_eq!(order(Sort::DateAdded), Order::Added);
        assert_eq!(order(Sort::Rating), Order::Rating);
        assert_eq!(order(Sort::Runtime), Order::Runtime);
        for s in [PlaceSetting::Auto, PlaceSetting::Films, PlaceSetting::Shows] {
            assert_eq!(api_setting(setting(s)), s);
        }
        for k in [Kind::Films, Kind::Shows] {
            assert_eq!(api_kind(kind(k)), k);
        }
    }
}
