// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The fake library's Explore: a small made-up catalogue of films and one of shows (none of
//! them real), some of them the library's own (two films; the show), answered as the core
//! answers (`crate::library`'s comment, "Explore"): Popular in its order, "Top rated" in a
//! window ordered by the score set, those without that score last; a list held "loading"
//! until released.

use super::{FakeLibrary, score};
use crate::CoreEvent;
use crate::library::{
    CastMember, Date, Details, EXPLORE_ITEMS, Explore, ExploreError, ExploreItem, ExploreList,
    ItemId, Kind, LibraryError, LibraryEvent, PictureId, QueryId, RatingSource, Ratings, Row,
    Window,
};

/// A made-up title of a catalogue: its TMDB id, title, year, popularity rank (none: not
/// among the popular), the narrowest window it was released (first aired) in, and the
/// library's item when it is one of the library's titles.
struct Entry {
    tmdb: u64,
    title: &'static str,
    year: u16,
    popular: Option<u16>,
    window: Window,
    in_library: Option<u64>,
}

const FILMS: [Entry; 7] = [
    Entry {
        tmdb: 910_001,
        title: "Glass Harbour",
        year: 2026,
        popular: Some(1),
        window: Window::Week,
        in_library: None,
    },
    Entry {
        tmdb: 900_101,
        title: "Ten Lanterns",
        year: 1999,
        popular: Some(2),
        window: Window::AllTime,
        in_library: Some(1),
    },
    Entry {
        tmdb: 910_003,
        title: "The Salt Road",
        year: 2026,
        popular: Some(3),
        window: Window::Month,
        in_library: None,
    },
    Entry {
        tmdb: 900_103,
        title: "Paper Boat",
        year: 2009,
        popular: Some(4),
        window: Window::AllTime,
        in_library: Some(3),
    },
    Entry {
        tmdb: 910_005,
        title: "North of Nowhere",
        year: 2026,
        popular: Some(5),
        window: Window::Year,
        in_library: None,
    },
    Entry {
        tmdb: 910_006,
        title: "Lantern Moth",
        year: 2026,
        popular: None,
        window: Window::Week,
        in_library: None,
    },
    Entry {
        tmdb: 910_007,
        title: "A Winter Orchard",
        year: 2025,
        popular: None,
        window: Window::Year,
        in_library: None,
    },
];

/// The shows: the library's one ([`super::show_item`]) among them.
const SHOWS: [Entry; 6] = [
    Entry {
        tmdb: 920_001,
        title: "Tidewater Station",
        year: 2026,
        popular: Some(1),
        window: Window::Week,
        in_library: None,
    },
    Entry {
        tmdb: 900_001,
        title: "Harbour Lights",
        year: 2015,
        popular: Some(2),
        window: Window::AllTime,
        in_library: Some(super::SHOW_ITEM),
    },
    Entry {
        tmdb: 920_002,
        title: "The Long Ledger",
        year: 2026,
        popular: Some(3),
        window: Window::Month,
        in_library: None,
    },
    Entry {
        tmdb: 920_003,
        title: "Copper Valley",
        year: 2026,
        popular: Some(4),
        window: Window::Year,
        in_library: None,
    },
    Entry {
        tmdb: 920_004,
        title: "Night Ferry Diaries",
        year: 2026,
        popular: None,
        window: Window::Week,
        in_library: None,
    },
    Entry {
        tmdb: 920_005,
        title: "Five Small Kingdoms",
        year: 2019,
        popular: None,
        window: Window::AllTime,
        in_library: None,
    },
];

fn catalogue(kind: Kind) -> &'static [Entry] {
    match kind {
        Kind::Films => &FILMS,
        Kind::Shows => &SHOWS,
    }
}

/// A catalogue title's title and year, by its kind and TMDB id.
pub(super) fn catalogue_title(kind: Kind, tmdb: u64) -> Option<(&'static str, u16)> {
    catalogue(kind)
        .iter()
        .find(|e| e.tmdb == tmdb)
        .map(|e| (e.title, e.year))
}

fn noun(kind: Kind) -> &'static str {
    match kind {
        Kind::Films => "film",
        Kind::Shows => "show",
    }
}

/// The made-up ratings of the catalogues' titles not in the library (the made-up ids of
/// films and shows apart, though TMDB's own may be the same for a film and a show).
pub(super) fn ratings(tmdb: u64) -> Ratings {
    match tmdb {
        910_001 => Ratings {
            imdb: score(74, Some(3_400)),
            rt_critics: score(81, Some(95)),
            rt_audience: score(57, Some(1_200)),
        },
        910_003 => Ratings {
            imdb: score(69, Some(1_150)),
            rt_critics: score(48, Some(40)),
            rt_audience: score(72, Some(640)),
        },
        // nothing from any source yet
        910_005 => Ratings::default(),
        910_006 => Ratings {
            imdb: score(81, Some(820)),
            rt_critics: None,
            rt_audience: score(90, Some(150)),
        },
        910_007 => Ratings {
            imdb: score(77, Some(5_600)),
            rt_critics: score(97, Some(130)),
            rt_audience: None,
        },
        920_001 => Ratings {
            imdb: score(80, Some(2_100)),
            rt_critics: score(88, Some(24)),
            rt_audience: score(54, Some(300)),
        },
        920_002 => Ratings {
            imdb: score(72, Some(900)),
            rt_critics: score(45, Some(11)),
            rt_audience: score(79, Some(150)),
        },
        // nothing from any source yet
        920_003 => Ratings::default(),
        920_004 => Ratings {
            imdb: score(85, Some(600)),
            rt_critics: None,
            rt_audience: score(91, Some(120)),
        },
        920_005 => Ratings {
            imdb: score(88, Some(41_000)),
            rt_critics: score(96, Some(48)),
            rt_audience: None,
        },
        _ => Ratings::default(),
    }
}

/// Whether a window takes a film released in `w` (the narrowest it is in).
fn within(list: Window, film: Window) -> bool {
    let wide = |w: Window| match w {
        Window::Week => 0,
        Window::Month => 1,
        Window::Year => 2,
        Window::AllTime => 3,
    };
    wide(film) <= wide(list)
}

impl FakeLibrary {
    /// The score "Top rated" is ordered by (the core follows `explore.top_rated_by`); a
    /// change says every "Top rated" list changed, as the core does.
    pub fn set_top_rated_by(&mut self, by: RatingSource) -> Vec<CoreEvent> {
        if self.top_rated_by == by {
            return Vec::new();
        }
        self.top_rated_by = by;
        let lists = [Kind::Films, Kind::Shows]
            .into_iter()
            .flat_map(|k| Window::ALL.map(|w| ExploreList::top_rated(k, w)))
            .map(|list| LibraryEvent::ExploreChanged { list, error: None }.into());
        // the library's "Top rated" rows too
        let rows = [Kind::Films, Kind::Shows].into_iter().flat_map(|kind| {
            Window::ALL.map(|w| {
                LibraryEvent::RowChanged {
                    row: Row::TopRated(w),
                    kind,
                }
                .into()
            })
        });
        lists.chain(rows).collect()
    }

    /// The list answers "loading" until [`FakeLibrary::release_explore`].
    pub fn hold_explore(&mut self, list: ExploreList) {
        self.held_lists.push(list);
    }

    /// A held list is there: the event the core sends.
    pub fn release_explore(&mut self, list: ExploreList) -> Vec<CoreEvent> {
        self.held_lists.retain(|l| *l != list);
        vec![LibraryEvent::ExploreChanged { list, error: None }.into()]
    }

    /// A catalogue's entry for a title, as an Explore list carries it.
    fn explore_entry(&self, kind: Kind, f: &Entry, rank: u16) -> ExploreItem {
        let own = f
            .in_library
            .and_then(|i| self.item(ItemId(i)))
            .and_then(|i| i.artwork.map(|a| (a.poster, a.backdrop)));
        let (poster, backdrop) = match (own, f.tmdb, kind) {
            (Some(art), ..) => art,
            // one of each without pictures on TMDB
            (None, 910_005 | 920_003, _) => (None, None),
            (None, _, Kind::Films) => (Some(PictureId(61)), Some(PictureId(62))),
            (None, _, Kind::Shows) => (Some(PictureId(63)), Some(PictureId(64))),
        };
        ExploreItem {
            kind,
            tmdb_id: f.tmdb,
            title: f.title.to_string(),
            year: Some(f.year),
            overview: Some(format!(
                "A made-up {} for the fake Explore ({}).",
                noun(kind),
                f.title
            )),
            poster,
            backdrop,
            ratings: super::ratings_of(f.tmdb),
            rank,
            in_library: f.in_library.map(ItemId),
        }
    }

    pub(super) fn explore(&self, id: QueryId, list: ExploreList) -> LibraryEvent {
        if self.held_lists.contains(&list) {
            return LibraryEvent::Explore {
                id,
                list,
                explore: Err(ExploreError::Loading),
            };
        }
        let kind = list.kind();
        let (titles, by) = match list.window() {
            None => {
                let mut titles: Vec<&Entry> = catalogue(kind)
                    .iter()
                    .filter(|f| f.popular.is_some())
                    .collect();
                titles.sort_by_key(|f| f.popular);
                (titles, None)
            }
            Some(w) => {
                let by = self.top_rated_by;
                let mut titles: Vec<&Entry> = catalogue(kind)
                    .iter()
                    .filter(|f| within(w, f.window))
                    .collect();
                // the best first, those without the score last (stable: the catalogue's order)
                titles.sort_by_key(|f| {
                    let s = super::ratings_of(f.tmdb).get(by).map(|s| s.value);
                    (s.is_none(), std::cmp::Reverse(s))
                });
                (titles, Some(by))
            }
        };
        let items = titles
            .into_iter()
            .zip(1u16..)
            .map(|(f, rank)| self.explore_entry(kind, f, rank))
            .collect();
        let mut items: Vec<ExploreItem> = items;
        items.truncate(EXPLORE_ITEMS);
        LibraryEvent::Explore {
            id,
            list,
            explore: Ok(Explore {
                items,
                by,
                refreshing: false,
            }),
        }
    }

    pub(super) fn explore_details(&self, id: QueryId, kind: Kind, tmdb_id: u64) -> LibraryEvent {
        let details = match catalogue(kind).iter().find(|f| f.tmdb == tmdb_id) {
            None => Err(ExploreError::Library(LibraryError::NoSuchItem)),
            Some(f) => match f.in_library.and_then(|i| self.item(ItemId(i))) {
                Some(item) => item.details.ok_or(ExploreError::Unreachable),
                None => Ok(Box::new(made_up(kind, f))),
            },
        };
        LibraryEvent::ExploreDetails {
            id,
            kind,
            tmdb_id,
            details,
        }
    }
}

/// A catalogue's title's details, as TMDB would give them: a film's runtime and director; a
/// show's episodes' runtime, seasons, years and creator (one has ended).
fn made_up(kind: Kind, f: &Entry) -> Details {
    let base = Details {
        title: f.title.to_string(),
        year: Some(f.year),
        overview: Some(format!(
            "A made-up {} for the fake Explore ({}).",
            noun(kind),
            f.title
        )),
        certification: Some("12".into()),
        date: Some(Date {
            year: f.year,
            month: 1,
            day: 9,
        }),
        tmdb_id: Some(f.tmdb),
        ratings: ratings(f.tmdb),
        // an even id's has a logo; the others' titles are drawn as text
        logo: f.tmdb.is_multiple_of(2).then_some(PictureId(match kind {
            Kind::Films => 13,
            Kind::Shows => 53,
        })),
        ..Details::default()
    };
    match kind {
        Kind::Films => Details {
            runtime: Some(std::time::Duration::from_secs(104 * 60)),
            genres: vec!["Drama".into(), "Mystery".into()],
            cast: vec![CastMember {
                name: "Ida Vell".into(),
                character: Some("The Cartographer".into()),
                profile: None,
            }],
            directors: vec!["Oren Pask".into()],
            writers: vec!["Oren Pask".into()],
            ..base
        },
        Kind::Shows => {
            let ended = f.tmdb == 920_005;
            Details {
                runtime: Some(std::time::Duration::from_secs(52 * 60)),
                genres: vec!["Drama".into(), "Crime".into()],
                cast: vec![
                    CastMember {
                        name: "Noor Halden".into(),
                        character: Some("The Stationmaster".into()),
                        profile: None,
                    },
                    CastMember {
                        name: "Bram Ostrow".into(),
                        character: Some("Ferryman".into()),
                        profile: None,
                    },
                ],
                creators: vec!["Sela March".into()],
                seasons: Some(if ended { 4 } else { 1 }),
                last_year: ended.then_some(2023),
                ..base
            }
        }
    }
}

impl FakeLibrary {
    /// The catalogues' titles (films, then shows, each in its order) whose title `hit`
    /// takes, as TMDB's search would find them: each with the library's item when it is
    /// the library's.
    pub(super) fn catalogue_hits(
        &self,
        hit: impl Fn(&str) -> bool,
    ) -> Vec<(crate::library::SearchTitle, Option<ItemId>)> {
        let mut out = Vec::new();
        for kind in [Kind::Films, Kind::Shows] {
            for (n, f) in catalogue(kind).iter().enumerate() {
                if !hit(f.title) {
                    continue;
                }
                let e = self.explore_entry(kind, f, u16::try_from(n + 1).unwrap_or(u16::MAX));
                // a made-up vote of TMDB's own users, none for the least known
                let tmdb_vote = (f.tmdb % 7 != 3).then(|| crate::library::Score {
                    value: u8::try_from(55 + f.tmdb % 30).unwrap_or(70),
                    votes: Some(u32::try_from(f.tmdb % 5000 + 40).unwrap_or(40)),
                });
                let title = crate::library::SearchTitle {
                    kind,
                    tmdb_id: e.tmdb_id,
                    title: e.title,
                    original_title: None,
                    year: e.year,
                    overview: e.overview,
                    poster: e.poster,
                    backdrop: e.backdrop,
                    ratings: e.ratings,
                    tmdb_vote,
                };
                out.push((title, e.in_library));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::fake::FakeLibrary;
    use crate::library::{FRESH, LibraryRequest};
    use crate::playback::fake::FakeSessions;

    fn details(
        lib: &mut FakeLibrary,
        s: &mut FakeSessions,
        kind: Kind,
        tmdb_id: u64,
    ) -> Result<Box<Details>, ExploreError> {
        match lib
            .request(
                &LibraryRequest::ExploreDetails {
                    id: QueryId(8),
                    kind,
                    tmdb_id,
                },
                s,
            )
            .as_slice()
        {
            [
                CoreEvent::Library(LibraryEvent::ExploreDetails {
                    kind: k, details, ..
                }),
            ] => {
                assert_eq!(*k, kind);
                details.clone()
            }
            other => panic!("not details: {other:?}"),
        }
    }

    fn explore(lib: &mut FakeLibrary, list: ExploreList) -> Result<Explore, ExploreError> {
        let mut s = FakeSessions::new();
        match lib
            .request(
                &LibraryRequest::Explore {
                    id: QueryId(7),
                    list,
                },
                &mut s,
            )
            .as_slice()
        {
            [CoreEvent::Library(LibraryEvent::Explore { id, explore, .. })] => {
                assert_eq!(*id, QueryId(7));
                explore.clone()
            }
            other => panic!("not Explore's answer: {other:?}"),
        }
    }

    /// Popular in its order, two of the library's linked; Top rated by the score set, those
    /// without it last; a held list loading until released; details of one not in the
    /// library, and of one that is (the library's own).
    #[test]
    fn explore_s_lists_and_details() {
        let mut lib = FakeLibrary::new();
        let popular = explore(&mut lib, ExploreList::Popular).expect("popular");
        assert_eq!(popular.by, None);
        let titles: Vec<&str> = popular.items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Glass Harbour",
                "Ten Lanterns",
                "The Salt Road",
                "Paper Boat",
                "North of Nowhere"
            ]
        );
        let linked: Vec<Option<ItemId>> = popular.items.iter().map(|i| i.in_library).collect();
        assert_eq!(linked, [None, Some(ItemId(1)), None, Some(ItemId(3)), None]);
        assert_eq!(
            popular.items[1].poster,
            Some(PictureId(11)),
            "the library's art"
        );
        assert!(popular.items[4].ratings.is_empty() && popular.items[4].poster.is_none());
        // varied ratings: some missing, some under FRESH, some at or over it
        let all: Vec<Ratings> = popular.items.iter().map(|i| i.ratings).collect();
        assert!(
            all.iter()
                .any(|r| r.rt_critics.is_some_and(|s| s.value < FRESH))
        );
        assert!(
            all.iter()
                .any(|r| r.rt_audience.is_some_and(|s| s.value < FRESH))
        );
        assert!(
            all.iter()
                .any(|r| r.rt_critics.is_some_and(|s| s.value >= FRESH))
        );
        assert!(all.iter().any(|r| r.rt_critics.is_none()));
        // this week's best by IMDb, then by the audience
        let week = explore(&mut lib, ExploreList::TopRated(Window::Week)).expect("week");
        assert_eq!(week.by, Some(RatingSource::Imdb));
        let titles: Vec<&str> = week.items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, ["Lantern Moth", "Glass Harbour"]);
        let changed = lib.set_top_rated_by(RatingSource::RtCritics);
        assert_eq!(
            changed.len(),
            16,
            "each window of each kind said changed, the lists and the rows"
        );
        assert!(lib.set_top_rated_by(RatingSource::RtCritics).is_empty());
        let year = explore(&mut lib, ExploreList::TopRated(Window::Year)).expect("year");
        let titles: Vec<&str> = year.items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "A Winter Orchard",
                "Glass Harbour",
                "The Salt Road",
                "North of Nowhere",
                "Lantern Moth"
            ],
            "without a critics' score last"
        );
        let ranks: Vec<u16> = year.items.iter().map(|i| i.rank).collect();
        assert_eq!(ranks, [1, 2, 3, 4, 5]);
        // loading, then there
        lib.hold_explore(ExploreList::Popular);
        assert_eq!(
            explore(&mut lib, ExploreList::Popular),
            Err(ExploreError::Loading)
        );
        assert_eq!(lib.release_explore(ExploreList::Popular).len(), 1);
        assert!(explore(&mut lib, ExploreList::Popular).is_ok());
        // details
        let mut s = FakeSessions::new();
        let ask = |lib: &mut FakeLibrary, s: &mut FakeSessions, tmdb_id| {
            details(lib, s, Kind::Films, tmdb_id)
        };
        let d = ask(&mut lib, &mut s, 910_007).expect("details");
        assert!(d.runtime.is_some() && !d.cast.is_empty());
        assert_eq!(d.ratings.rt_critics.map(|s| s.value), Some(97));
        let own = ask(&mut lib, &mut s, 900_101).expect("the library's");
        assert_eq!(own.title, "Ten Lanterns");
        assert_eq!(
            ask(&mut lib, &mut s, 1),
            Err(ExploreError::Library(LibraryError::NoSuchItem))
        );
    }

    /// The shows' lists as the films': Popular in its order, the library's show linked to
    /// its show's item; Top rated by the score set; held and released; a show's details with
    /// its seasons and years; a film's id isn't a show's.
    #[test]
    fn explore_s_shows_as_the_films() {
        let mut lib = FakeLibrary::new();
        let popular = explore(&mut lib, ExploreList::PopularShows).expect("popular");
        assert_eq!(popular.by, None);
        assert!(popular.items.iter().all(|i| i.kind == Kind::Shows));
        let titles: Vec<&str> = popular.items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Tidewater Station",
                "Harbour Lights",
                "The Long Ledger",
                "Copper Valley"
            ]
        );
        let linked: Vec<Option<ItemId>> = popular.items.iter().map(|i| i.in_library).collect();
        assert_eq!(linked, [None, Some(super::super::show_item()), None, None]);
        let own = lib
            .item(super::super::show_item())
            .expect("the show's item");
        assert_eq!(own.kind(), crate::library::ItemKind::Show);
        assert_eq!(
            popular.items[1].poster,
            Some(PictureId(51)),
            "the show's art"
        );
        assert_eq!(popular.items[0].poster, Some(PictureId(63)));
        assert!(popular.items[3].ratings.is_empty() && popular.items[3].poster.is_none());
        assert!(
            popular
                .items
                .iter()
                .any(|i| i.ratings.rt_critics.is_some_and(|s| s.value < FRESH))
        );
        // this week's best by IMDb; of all time by the critics, without their score last
        let week = explore(&mut lib, ExploreList::TopRatedShows(Window::Week)).expect("week");
        assert_eq!(week.by, Some(RatingSource::Imdb));
        let titles: Vec<&str> = week.items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, ["Night Ferry Diaries", "Tidewater Station"]);
        let changed = lib.set_top_rated_by(RatingSource::RtCritics);
        assert!(
            changed.contains(&CoreEvent::from(LibraryEvent::ExploreChanged {
                list: ExploreList::TopRatedShows(Window::AllTime),
                error: None,
            }))
        );
        let all = explore(&mut lib, ExploreList::TopRatedShows(Window::AllTime)).expect("all");
        let titles: Vec<&str> = all.items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Harbour Lights",
                "Five Small Kingdoms",
                "Tidewater Station",
                "The Long Ledger",
                "Copper Valley",
                "Night Ferry Diaries"
            ]
        );
        // held: the films' list of the same name isn't
        lib.hold_explore(ExploreList::PopularShows);
        assert_eq!(
            explore(&mut lib, ExploreList::PopularShows),
            Err(ExploreError::Loading)
        );
        assert!(explore(&mut lib, ExploreList::Popular).is_ok());
        assert_eq!(lib.release_explore(ExploreList::PopularShows).len(), 1);
        assert!(explore(&mut lib, ExploreList::PopularShows).is_ok());
        // details: one that has ended, one that runs, the library's own
        let mut s = FakeSessions::new();
        let ended = details(&mut lib, &mut s, Kind::Shows, 920_005).expect("details");
        assert_eq!(
            (ended.year, ended.last_year, ended.seasons),
            (Some(2019), Some(2023), Some(4))
        );
        assert!(!ended.cast.is_empty() && !ended.creators.is_empty());
        let runs = details(&mut lib, &mut s, Kind::Shows, 920_001).expect("details");
        assert_eq!((runs.last_year, runs.seasons), (None, Some(1)));
        let own = details(&mut lib, &mut s, Kind::Shows, 900_001).expect("the library's");
        assert_eq!(own.title, "Harbour Lights");
        assert_eq!(
            details(&mut lib, &mut s, Kind::Shows, 910_001),
            Err(ExploreError::Library(LibraryError::NoSuchItem)),
            "a film's id"
        );
        assert_eq!(
            ExploreList::top_rated(Kind::Shows, Window::Year),
            ExploreList::TopRatedShows(Window::Year)
        );
        assert_eq!(ExploreList::popular(Kind::Films).kind(), Kind::Films);
        assert_eq!(ExploreList::PopularShows.window(), None);
    }
}
