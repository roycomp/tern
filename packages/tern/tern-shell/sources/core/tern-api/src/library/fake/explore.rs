// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The fake library's Explore: a small made-up catalogue of films (none of them real), two
//! of them the library's own, answered as the core answers (`crate::library`'s comment,
//! "Explore"): Popular in its order, "Top rated" in a window ordered by the score set, those
//! without that score last; a list held "loading" until released.

use super::{FakeLibrary, score};
use crate::CoreEvent;
use crate::library::{
    CastMember, Date, Details, EXPLORE_ITEMS, Explore, ExploreError, ExploreItem, ExploreList,
    ItemId, LibraryError, LibraryEvent, PictureId, QueryId, RatingSource, Ratings, Window,
};

/// A made-up film of the catalogue: its TMDB id, title, year, popularity rank (none: not
/// among the popular), the narrowest window it was released in, and the library's item when
/// it is one of the library's films.
struct Film {
    tmdb: u64,
    title: &'static str,
    year: u16,
    popular: Option<u16>,
    window: Window,
    in_library: Option<u64>,
}

const CATALOGUE: [Film; 7] = [
    Film {
        tmdb: 910_001,
        title: "Glass Harbour",
        year: 2026,
        popular: Some(1),
        window: Window::Week,
        in_library: None,
    },
    Film {
        tmdb: 900_101,
        title: "Ten Lanterns",
        year: 1999,
        popular: Some(2),
        window: Window::AllTime,
        in_library: Some(1),
    },
    Film {
        tmdb: 910_003,
        title: "The Salt Road",
        year: 2026,
        popular: Some(3),
        window: Window::Month,
        in_library: None,
    },
    Film {
        tmdb: 900_103,
        title: "Paper Boat",
        year: 2009,
        popular: Some(4),
        window: Window::AllTime,
        in_library: Some(3),
    },
    Film {
        tmdb: 910_005,
        title: "North of Nowhere",
        year: 2026,
        popular: Some(5),
        window: Window::Year,
        in_library: None,
    },
    Film {
        tmdb: 910_006,
        title: "Lantern Moth",
        year: 2026,
        popular: None,
        window: Window::Week,
        in_library: None,
    },
    Film {
        tmdb: 910_007,
        title: "A Winter Orchard",
        year: 2025,
        popular: None,
        window: Window::Year,
        in_library: None,
    },
];

/// The made-up ratings of the catalogue's films not in the library.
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
        Window::ALL
            .into_iter()
            .map(|w| {
                LibraryEvent::ExploreChanged {
                    list: ExploreList::TopRated(w),
                    error: None,
                }
                .into()
            })
            .collect()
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

    /// The catalogue's entry for a film, as an Explore list carries it.
    fn explore_entry(&self, f: &Film, rank: u16) -> ExploreItem {
        let own = f
            .in_library
            .and_then(|i| self.item(ItemId(i)))
            .and_then(|i| i.artwork.map(|a| (a.poster, a.backdrop)));
        let (poster, backdrop) = match (own, f.tmdb) {
            (Some(art), _) => art,
            // one without pictures on TMDB
            (None, 910_005) => (None, None),
            (None, _) => (Some(PictureId(61)), Some(PictureId(62))),
        };
        ExploreItem {
            tmdb_id: f.tmdb,
            title: f.title.to_string(),
            year: Some(f.year),
            overview: Some(format!(
                "A made-up film for the fake Explore ({}).",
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
        let (items, by) = match list {
            ExploreList::Popular => {
                let mut films: Vec<&Film> =
                    CATALOGUE.iter().filter(|f| f.popular.is_some()).collect();
                films.sort_by_key(|f| f.popular);
                let items = films
                    .into_iter()
                    .zip(1u16..)
                    .map(|(f, rank)| self.explore_entry(f, rank))
                    .collect();
                (items, None)
            }
            ExploreList::TopRated(w) => {
                let by = self.top_rated_by;
                let mut films: Vec<&Film> =
                    CATALOGUE.iter().filter(|f| within(w, f.window)).collect();
                // the best first, those without the score last (stable: the catalogue's order)
                films.sort_by_key(|f| {
                    let s = super::ratings_of(f.tmdb).get(by).map(|s| s.value);
                    (s.is_none(), std::cmp::Reverse(s))
                });
                let items = films
                    .into_iter()
                    .zip(1u16..)
                    .map(|(f, rank)| self.explore_entry(f, rank))
                    .collect();
                (items, Some(by))
            }
        };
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

    pub(super) fn explore_details(&self, id: QueryId, tmdb_id: u64) -> LibraryEvent {
        let details = match CATALOGUE.iter().find(|f| f.tmdb == tmdb_id) {
            None => Err(ExploreError::Library(LibraryError::NoSuchItem)),
            Some(f) => match f.in_library.and_then(|i| self.item(ItemId(i))) {
                Some(item) => item.details.ok_or(ExploreError::Unreachable),
                None => Ok(Box::new(Details {
                    title: f.title.to_string(),
                    year: Some(f.year),
                    overview: Some(format!(
                        "A made-up film for the fake Explore ({}).",
                        f.title
                    )),
                    runtime: Some(std::time::Duration::from_secs(104 * 60)),
                    genres: vec!["Drama".into(), "Mystery".into()],
                    certification: Some("12".into()),
                    cast: vec![CastMember {
                        name: "Ida Vell".into(),
                        character: Some("The Cartographer".into()),
                    }],
                    directors: vec!["Oren Pask".into()],
                    date: Some(Date {
                        year: f.year,
                        month: 1,
                        day: 9,
                    }),
                    tmdb_id: Some(f.tmdb),
                    ratings: ratings(f.tmdb),
                    ..Details::default()
                })),
            },
        };
        LibraryEvent::ExploreDetails {
            id,
            tmdb_id,
            details,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::fake::FakeLibrary;
    use crate::library::{FRESH, LibraryRequest};
    use crate::playback::fake::FakeSessions;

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
        assert_eq!(changed.len(), 4, "each window said changed");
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
        let ask = |lib: &mut FakeLibrary, s: &mut FakeSessions, tmdb_id| match lib
            .request(
                &LibraryRequest::ExploreDetails {
                    id: QueryId(8),
                    tmdb_id,
                },
                s,
            )
            .as_slice()
        {
            [CoreEvent::Library(LibraryEvent::ExploreDetails { details, .. })] => details.clone(),
            other => panic!("not details: {other:?}"),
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
}
