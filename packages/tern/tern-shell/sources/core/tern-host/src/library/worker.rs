// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's worker thread: the store repaired if that was asked for and opened, then the
//! UI's library requests and the loop's records carried out in order, each answer and change
//! sent to the loop.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

use tern_api::library::{
    EXPLORE_ITEMS, EXPLORE_POPULAR_FOR, EXPLORE_TOP_FOR, Explore, ExploreError, ExploreList, Item,
    ItemId, Kind, LibraryError, LibraryEvent, LibraryRequest, List, MAX_ITEMS, MAX_ROW,
    MAX_TOP_OF_YEAR, NotYet, QueryId, Recording, Row, Season, ShowEpisodes, ShowId, Sort,
    StoreHealth,
};
use tern_library::scan::Source;
use tern_library::store::ratings::InLibrary;
use tern_library::store::repair;
use tern_library::store::{FileId, Library};

use super::recorder::Save;
use super::{Job, LibraryNote, WallClock};
use crate::api::library as conv;

/// Sends news to the loop (a `Note` and a wake-up; nothing once the loop is gone).
pub(crate) type Notify = Arc<dyn Fn(LibraryNote) + Send + Sync>;

pub(super) struct Worker {
    pub(super) path: PathBuf,
    /// The pictures' files: a repair of the store finds those of its lost rows there.
    pub(super) pictures: tern_library::pictures::Cache,
    /// The store couldn't be opened, as it is damaged.
    pub(super) damaged: bool,
    /// For the `stat` of a file played between two scans.
    pub(super) source: Box<dyn Source + Send>,
    pub(super) wall: WallClock,
    pub(super) notify: Notify,
    /// The TMDB thread's: a title's artwork to list is asked of it.
    pub(super) fetch: std::sync::Arc<super::fetcher::FetchShared>,
    /// The probe's: a file's information is asked of it.
    pub(super) probe: Option<super::probe::ProbeAsk>,
    /// IntroDB's data: an episode's marks are looked up in it.
    pub(super) introdb: tern_library::introdb::Kept,
}

impl Worker {
    /// Repairs the store if the last run was asked to, opens it (saying so to the library's
    /// other threads, which wait for it), then carries out the jobs until the loop's end of
    /// the queue goes and none waits.
    pub(super) fn run(mut self, jobs: Receiver<Job>, ready: Vec<Sender<bool>>) {
        let repaired = repair::at_start(&self.path, &self.pictures);
        match &repaired {
            Some(Ok(r)) => log!(
                "library: {} repaired: marks lost: {:?}, {} other row(s) to fetch again, {} made \
                 again from the indexes; the damaged one is kept beside it",
                self.path.display(),
                r.marks_lost,
                r.refetched,
                r.rebuilt
            ),
            Some(Err(e)) => log!("library: {} not repaired: {e}", self.path.display()),
            None => {}
        }
        let mut lib = match super::open_or_why(&self.path) {
            Ok(lib) => Some(lib),
            Err(e) => {
                self.damaged = e.damage();
                None
            }
        };
        for r in ready {
            let _ = r.send(lib.is_some());
        }
        if lib.is_some() {
            log!("library: {} open", self.path.display());
        }
        if let Some(r) = repaired {
            self.tell(LibraryEvent::StoreRepaired {
                repair: r.ok().map(conv::repair),
            });
        }
        for job in jobs {
            match job {
                Job::Ask(r) => self.ask(lib.as_mut(), r),
                Job::Save(s) => {
                    if let Some(lib) = lib.as_mut() {
                        self.save(lib, s);
                    }
                }
                // always answered: the loop waits for it to say the marks
                Job::Follow { open, item } => {
                    let facts = lib
                        .as_mut()
                        .map(|lib| super::marks::look_up(lib, &self.introdb, item))
                        .unwrap_or_default();
                    (self.notify)(LibraryNote::Follows { open, facts });
                }
                Job::ForgetPlace { root, keep } => {
                    if let Some(lib) = lib.as_mut() {
                        self.forget_place(lib, &root, keep);
                    }
                }
            }
        }
    }

    fn tell(&self, e: LibraryEvent) {
        (self.notify)(LibraryNote::Event(e, Vec::new()));
    }

    /// `e`, about `items` of the store: their files go with it, for the loop.
    fn tell_with(&self, e: LibraryEvent, items: &[tern_library::store::Item]) {
        let files = items
            .iter()
            .map(|i| (conv::item_id(i.file), i.path.clone()))
            .collect();
        (self.notify)(LibraryNote::Event(e, files));
    }

    fn ask(&mut self, lib: Option<&mut Library>, r: LibraryRequest) {
        let Some(lib) = lib else {
            return match r {
                LibraryRequest::CheckStore if self.damaged => {
                    self.tell(LibraryEvent::StoreChecked {
                        health: StoreHealth::Damaged { marks: false },
                    })
                }
                LibraryRequest::RepairStore if self.damaged => self.repair_store(),
                r => self.refuse(r, LibraryError::NoLibrary),
            };
        };
        match r {
            LibraryRequest::Row {
                id,
                row,
                kind,
                limit,
            } => {
                let limit = usize::from(limit.min(MAX_ROW));
                let k = conv::kind(kind);
                if kind == Kind::Films {
                    return self.film_row(lib, id, row, limit);
                }
                let found = match row {
                    Row::Resume => lib.resume_row(k, limit),
                    Row::RecentlyAdded if kind == Kind::Shows => lib.recent_shows_row(limit),
                    Row::RecentlyAdded => lib.recent_row(k, limit),
                    // films have no "next": theirs is the films in progress
                    Row::Continue if kind == Kind::Films => lib.resume_row(k, limit),
                    Row::Continue => lib.continue_row(limit, (self.wall)()),
                    Row::TopOfYear => return self.top_of_year(lib, id, kind, None, limit),
                    Row::TopRated(w) => return self.top_of_year(lib, id, kind, Some(w), limit),
                };
                match found {
                    Ok(stored) => self.tell_with(
                        LibraryEvent::Row {
                            id,
                            row,
                            kind,
                            items: Ok(stored.iter().map(conv::item).collect()),
                        },
                        &stored,
                    ),
                    Err(e) => self.tell(LibraryEvent::Row {
                        id,
                        row,
                        kind,
                        items: Err(conv::error(&e)),
                    }),
                }
            }
            LibraryRequest::All {
                id,
                kind: Kind::Shows,
                sort,
            } => self.shows(lib, id, sort),
            LibraryRequest::All { id, kind, sort } => {
                // films each once, a shown collection in place of its films
                let found = order(lib, kind, sort)
                    .and_then(|order| lib.film_list(order, MAX_ITEMS).map_err(|e| conv::error(&e)));
                match found {
                    Ok((entries, truncated)) => {
                        let list = List {
                            truncated,
                            items: entries.iter().map(conv::entry).collect(),
                        };
                        self.tell_with(
                            LibraryEvent::All {
                                id,
                                kind,
                                sort,
                                list: Ok(list),
                            },
                            &films_of(&entries),
                        );
                    }
                    Err(e) => self.tell(LibraryEvent::All {
                        id,
                        kind,
                        sort,
                        list: Err(e),
                    }),
                }
            }
            LibraryRequest::Play { session, item } => {
                let found = resolve(lib, item);
                (self.notify)(LibraryNote::Resolved {
                    session,
                    item,
                    found,
                });
            }
            LibraryRequest::SetWatched { item, watched } => {
                let now = (self.wall)();
                // a whole show not watched starts over: out of the continue row too
                let over = !watched && conv::show_of_item(item).is_some();
                self.mark(
                    lib,
                    LibraryRequest::SetWatched { item, watched },
                    |lib, f| {
                        lib.set_watched(f, watched, now)?;
                        if over {
                            lib.forget_last_played(f)?;
                        }
                        Ok(())
                    },
                );
            }
            LibraryRequest::ClearResume { item } => {
                self.mark(lib, LibraryRequest::ClearResume { item }, |lib, f| {
                    lib.clear_resume(f)
                });
            }
            LibraryRequest::Remove { item } => self.remove(lib, item),
            LibraryRequest::SetSeasonWatched {
                show,
                season,
                watched,
            } => self.season_watched(lib, show, season, watched),
            LibraryRequest::RemoveSeason { show, season } => self.remove_season(lib, show, season),
            LibraryRequest::Artwork { item } => match self.title_of(lib, item) {
                // the TMDB thread asks and answers (or says it can't)
                Ok((_, _, kind, tmdb)) => {
                    if !self.fetch.want_artwork(item, kind, tmdb) {
                        self.tell(LibraryEvent::Artwork {
                            item,
                            choices: Err(LibraryError::Unreachable),
                        });
                    }
                }
                Err(e) => self.tell(LibraryEvent::Artwork {
                    item,
                    choices: Err(e),
                }),
            },
            LibraryRequest::SetArtwork {
                item,
                poster,
                backdrop,
            } => {
                let r = LibraryRequest::SetArtwork {
                    item,
                    poster,
                    backdrop,
                };
                let (group, title, kind, _) = match self.title_of(lib, item) {
                    Ok(t) => t,
                    Err(e) => return self.refuse(r, e),
                };
                let pic = |p: Option<tern_api::library::PictureId>| match p {
                    Some(p) => conv::store_picture(p).map(Some),
                    None => Some(None),
                };
                let (Some(poster), Some(backdrop)) = (pic(poster), pic(backdrop)) else {
                    return self.refuse(r, LibraryError::NoPicture);
                };
                // a backdrop of the size in use (the chooser lists them at it)
                let sizes = (tern_library::tmdb::api::POSTER, self.fetch.backdrop_size());
                match lib.set_artwork(title, poster, backdrop, sizes) {
                    Ok(true) => {
                        // the chosen ones are fetched if they aren't there yet
                        self.fetch.kick();
                        super::fetcher::tell_group(&self.notify, lib, group, kind);
                    }
                    Ok(false) => self.refuse(r, LibraryError::NoPicture),
                    Err(e) => self.refuse(r, conv::error(&e)),
                }
            }
            // the TMDB thread does it between two steps, and answers (or says it can't)
            LibraryRequest::ResetArtwork => {
                if let Err(e) = self.fetch.want_reset() {
                    self.refuse(LibraryRequest::ResetArtwork, e);
                }
            }
            LibraryRequest::CheckStore => match lib.check() {
                Ok(h) => {
                    log!("library: the store checked: {h:?}");
                    self.tell(LibraryEvent::StoreChecked {
                        health: conv::health(h),
                    });
                }
                Err(e) => self.refuse(r, conv::error(&e)),
            },
            LibraryRequest::RepairStore => self.repair_store(),
            LibraryRequest::Places { id } => {
                let places = lib
                    .place_summaries()
                    .map(|p| p.into_iter().map(conv::place).collect())
                    .map_err(|e| conv::error(&e));
                self.tell(LibraryEvent::Places { id, places });
            }
            LibraryRequest::SetPlace { place, setting } => {
                let r = LibraryRequest::SetPlace { place, setting };
                let Some(id) = conv::store_place(place) else {
                    return self.refuse(r, LibraryError::NoSuchItem);
                };
                let done = lib
                    .set_place_kind(id, conv::setting(setting))
                    .and_then(|()| lib.place_summaries());
                match done {
                    Ok(all) => match all.into_iter().find(|p| p.place.id == id) {
                        Some(p) => self.tell(LibraryEvent::Place {
                            place: conv::place(p),
                        }),
                        None => self.refuse(r, LibraryError::NoSuchItem),
                    },
                    Err(e) => self.refuse(r, conv::error(&e)),
                }
            }
            LibraryRequest::Episodes { id, show } => self.episodes(lib, id, show),
            LibraryRequest::Details { id, item } => {
                if let Some(tmdb) = conv::collection_of_item(item) {
                    return self.collection(lib, id, item, tmdb);
                }
                if let Some(group) = conv::show_of_item(item) {
                    let found = match lib.show(group) {
                        Ok(Some(s)) => Ok(conv::show_item(&s)),
                        Ok(None) => Err(LibraryError::NoSuchItem),
                        Err(e) => Err(conv::error(&e)),
                    };
                    return self.tell(LibraryEvent::Details {
                        id,
                        item,
                        details: found,
                    });
                }
                let found = match conv::file_id(item).map(|f| lib.item(f)) {
                    Some(Ok(Some((stored, _)))) => Ok(stored),
                    Some(Ok(None)) | None => Err(LibraryError::NoSuchItem),
                    Some(Err(e)) => Err(conv::error(&e)),
                };
                match found {
                    Ok(stored) => self.tell_with(
                        LibraryEvent::Details {
                            id,
                            item,
                            details: Ok(conv::item(&stored)),
                        },
                        std::slice::from_ref(&stored),
                    ),
                    Err(e) => self.tell(LibraryEvent::Details {
                        id,
                        item,
                        details: Err(e),
                    }),
                }
            }
            LibraryRequest::Explore { id, list } => self.explore(lib, id, list),
            LibraryRequest::ExploreDetails { id, kind, tmdb_id } => {
                self.explore_details(id, kind, tmdb_id);
            }
            LibraryRequest::FileInfo { id, item } => self.file_info(lib, id, item),
            // the scanner's, the pictures' thread's, the search's and the requests' thread's,
            // never sent here
            LibraryRequest::Scan
            | LibraryRequest::Picture { .. }
            | LibraryRequest::Search { .. }
            | LibraryRequest::RequestTitle { .. }
            | LibraryRequest::RequestSeasons { .. }
            | LibraryRequest::ArrStatus { .. }
            | LibraryRequest::ArrHookPreview { .. }
            | LibraryRequest::ArrHookInstall { .. }
            | LibraryRequest::ArrHookRemove { .. }
            | LibraryRequest::ArrTitleState { .. }
            | LibraryRequest::ArrChoices { .. } => {}
        }
    }

    /// The store's repair asked of the program's next start; the loop ends this one when it
    /// hears so.
    fn repair_store(&self) {
        match repair::ask(&self.path) {
            Ok(()) => self.tell(LibraryEvent::StoreRepairing),
            Err(e) => {
                log!("library: can't ask for a repair of the store: {e}");
                let code = tern_library::sqlite::SQLITE_IOERR;
                self.refuse(LibraryRequest::RepairStore, LibraryError::Store { code });
            }
        }
    }

    /// A row of films (the API's comment, "Versions and collections"): each film once, a
    /// shown collection in place of its films; the films in progress as films.
    fn film_row(&self, lib: &mut Library, id: QueryId, row: Row, limit: usize) {
        let kind = Kind::Films;
        let found = match row {
            // films have no "next": theirs is the films in progress
            Row::Resume | Row::Continue => lib.resume_films(limit).map(|items| {
                items
                    .into_iter()
                    .map(|i| tern_library::store::films::Entry::Film(Box::new(i)))
                    .collect()
            }),
            Row::RecentlyAdded => lib.recent_films(limit),
            Row::TopOfYear => return self.top_of_year(lib, id, kind, None, limit),
            Row::TopRated(w) => return self.top_of_year(lib, id, kind, Some(w), limit),
        };
        match found {
            Ok(entries) => self.tell_with(
                LibraryEvent::Row {
                    id,
                    row,
                    kind,
                    items: Ok(entries.iter().map(conv::entry).collect()),
                },
                &films_of(&entries),
            ),
            Err(e) => self.tell(LibraryEvent::Row {
                id,
                row,
                kind,
                items: Err(conv::error(&e)),
            }),
        }
    }

    /// A collection's entry with its films on the box, in release order (`Details` of it).
    fn collection(&self, lib: &mut Library, id: QueryId, item: ItemId, tmdb: i64) {
        match lib.collection_films(tmdb) {
            Ok(Some((c, films))) => {
                let members = films.iter().map(conv::item).collect();
                self.tell_with(
                    LibraryEvent::Details {
                        id,
                        item,
                        details: Ok(conv::collection_item(&c, members)),
                    },
                    &films,
                );
            }
            Ok(None) => self.tell(LibraryEvent::Details {
                id,
                item,
                details: Err(LibraryError::NoSuchItem),
            }),
            Err(e) => self.tell(LibraryEvent::Details {
                id,
                item,
                details: Err(conv::error(&e)),
            }),
        }
    }

    /// "Top of the year" (`tern_api::library::Row::TopOfYear`), or "Top rated" in `window`
    /// (`Row::TopRated`, by `explore.top_rated_by`'s score), of `kind` at the wall clock's
    /// now: not yet while no ratings of the kind were fetched; the films' files go with it,
    /// for the loop (a show's item is played by its own request).
    fn top_of_year(
        &self,
        lib: &mut Library,
        id: QueryId,
        kind: Kind,
        window: Option<tern_api::library::Window>,
        limit: usize,
    ) {
        let row = window.map_or(Row::TopOfYear, Row::TopRated);
        let by = self.fetch.explore_state().by;
        let answer = |items| {
            self.tell(LibraryEvent::Row {
                id,
                row,
                kind,
                items,
            })
        };
        match lib.ratings_kept(conv::title_kind(kind)) {
            Ok(true) => {}
            Ok(false) => return answer(Err(LibraryError::NotYet(NotYet::Ratings))),
            Err(e) => return answer(Err(conv::error(&e))),
        }
        let limit = limit.min(usize::from(MAX_TOP_OF_YEAR));
        let now = (self.wall)();
        let films = |lib: &mut Library| match window {
            None => lib.top_film_entries(now, limit),
            Some(w) => lib.top_rated_film_entries(now, conv::window(w), by, limit),
        };
        let shows = |lib: &mut Library| match window {
            None => lib.top_shows(now, limit),
            Some(w) => lib.top_rated_shows(now, conv::window(w), by, limit),
        };
        match kind {
            Kind::Films => match films(lib) {
                Ok(entries) => self.tell_with(
                    LibraryEvent::Row {
                        id,
                        row,
                        kind,
                        items: Ok(entries.iter().map(conv::entry).collect()),
                    },
                    &films_of(&entries),
                ),
                Err(e) => answer(Err(conv::error(&e))),
            },
            Kind::Shows => answer(
                shows(lib)
                    .map(|shows| shows.iter().map(conv::show_item).collect())
                    .map_err(|e| conv::error(&e)),
            ),
        }
    }

    /// An Explore list, answered at once: as kept on the box (fetched again when older than
    /// its time, `refreshing`), else `Loading` while the TMDB thread fetches it, or why it
    /// can't be had. Its library films' files go with it, for the loop (a show's item is
    /// played by its own request).
    fn explore(&self, lib: &mut Library, id: tern_api::library::QueryId, list: ExploreList) {
        let answer = |explore, files: &[tern_library::store::Item]| {
            self.tell_with(LibraryEvent::Explore { id, list, explore }, files);
        };
        let st = self.fetch.explore_state();
        if let Some(e) = st.refusal {
            return answer(Err(e), &[]);
        }
        let wish = conv::explore_list(list, st.by);
        let kept = match lib.explore_list(&wish.key()) {
            Ok(k) => k.filter(|k| k.language == st.scope),
            Err(e) => return answer(Err(ExploreError::Library(conv::error(&e))), &[]),
        };
        let fetch = || {
            self.fetch
                .want_explore(tern_library::tmdb::fetch::ExploreWish::List(wish), None)
        };
        let Some(kept) = kept else {
            let e = match fetch() {
                Ok(()) => ExploreError::Loading,
                Err(e) => e,
            };
            return answer(Err(e), &[]);
        };
        let max_age = match list.window() {
            None => EXPLORE_POPULAR_FOR,
            Some(_) => EXPLORE_TOP_FOR,
        };
        let age = (self.wall)().saturating_sub(kept.fetched);
        let old = u64::try_from(age).map_or(true, |a| a >= max_age.as_secs());
        let refreshing = old && fetch().is_ok();
        let mut files = Vec::new();
        for i in &kept.items {
            if let Some(InLibrary::Film(f)) = i.in_library
                && let Ok(Some((item, _))) = lib.item(f)
            {
                files.push(item);
            }
        }
        let by = kept
            .by
            .as_deref()
            .and_then(tern_core::prefs::RatingSource::parse)
            .map(conv::rating_source);
        let explore = Explore {
            items: kept
                .items
                .iter()
                .filter_map(|r| conv::explore_item(kept.kind, r))
                .take(EXPLORE_ITEMS)
                .collect(),
            by,
            refreshing,
        };
        answer(Ok(explore), &files);
    }

    /// A file's information: its row found here, the probe asked (which answers); a show,
    /// a file the library hasn't or one missing now answered here.
    fn file_info(
        &self,
        lib: &mut tern_library::store::Library,
        id: tern_api::library::QueryId,
        item: ItemId,
    ) {
        let found = match conv::file_id(item).map(|f| lib.item(f)) {
            Some(Ok(Some((_, true)))) => Err(LibraryError::Missing),
            Some(Ok(Some((stored, false)))) => Ok(stored),
            Some(Ok(None)) | None => Err(LibraryError::NoSuchItem),
            Some(Err(e)) => Err(conv::error(&e)),
        };
        let asked = found.and_then(|stored| {
            let job = super::probe::ProbeJob {
                id,
                item,
                file: stored.file,
                path: stored.path,
                size: stored.size,
                mtime_ns: stored.mtime_ns,
                reply: None,
            };
            match &self.probe {
                Some(p) => p.ask(job),
                None => Err(LibraryError::Probe(tern_api::library::ProbeError::NoProbe)),
            }
        });
        if let Err(e) = asked {
            self.tell(LibraryEvent::FileInfo {
                id,
                item,
                info: Err(e),
            });
        }
    }

    /// A film's or a show's details by its kind and TMDB id: from memory when fetched
    /// lately, else asked of the TMDB thread (which answers), or why it can't be had.
    fn explore_details(&self, id: tern_api::library::QueryId, kind: Kind, tmdb_id: u64) {
        let answer = |details| {
            self.tell(LibraryEvent::ExploreDetails {
                id,
                kind,
                tmdb_id,
                details,
            });
        };
        let title_kind = conv::title_kind(kind);
        if let Some(d) = self.fetch.kept_title(title_kind, tmdb_id) {
            return answer(Ok(d));
        }
        let Some(tmdb) = i64::try_from(tmdb_id).ok().filter(|t| *t > 0) else {
            return answer(Err(ExploreError::Library(LibraryError::NoSuchItem)));
        };
        let wish = tern_library::tmdb::fetch::ExploreWish::Details(title_kind, tmdb);
        if let Err(e) = self.fetch.want_explore(wish, Some(id)) {
            answer(Err(e));
        }
    }

    /// The shows grouped (each its episodes as one item), then the files of the shelf not
    /// recognised as episodes.
    fn shows(
        &self,
        lib: &mut Library,
        id: tern_api::library::QueryId,
        sort: tern_api::library::Sort,
    ) {
        let kind = Kind::Shows;
        let order = match order(lib, kind, sort) {
            Ok(o) => o,
            Err(e) => {
                return self.tell(LibraryEvent::All {
                    id,
                    kind,
                    sort,
                    list: Err(e),
                });
            }
        };
        let found = lib.show_list(order, MAX_ITEMS + 1).and_then(|shows| {
            let left = (MAX_ITEMS + 1).saturating_sub(shows.len());
            Ok((shows, lib.unrecognised_of(conv::kind(kind), left)?))
        });
        match found {
            Ok((shows, mut others)) => {
                let mut items: Vec<Item> = shows.iter().map(conv::show_item).collect();
                items.extend(others.iter().map(conv::item));
                let truncated = items.len() > MAX_ITEMS;
                items.truncate(MAX_ITEMS);
                others.truncate(MAX_ITEMS.saturating_sub(shows.len()));
                self.tell_with(
                    LibraryEvent::All {
                        id,
                        kind,
                        sort,
                        list: Ok(List { truncated, items }),
                    },
                    &others,
                );
            }
            Err(e) => self.tell(LibraryEvent::All {
                id,
                kind,
                sort,
                list: Err(conv::error(&e)),
            }),
        }
    }

    /// A show's own item and its seasons on the box, each with its episodes in order.
    fn episodes(&self, lib: &mut Library, id: tern_api::library::QueryId, show: ShowId) {
        let (episodes, files) = match show_episodes(lib, show) {
            Ok((e, files)) => (Ok(e), files),
            Err(e) => (Err(e), Vec::new()),
        };
        self.tell_with(LibraryEvent::Episodes { id, show, episodes }, &files);
    }

    fn refuse(&self, request: LibraryRequest, refusal: LibraryError) {
        match request {
            LibraryRequest::Row { id, row, kind, .. } => self.tell(LibraryEvent::Row {
                id,
                row,
                kind,
                items: Err(refusal),
            }),
            LibraryRequest::All { id, kind, sort } => self.tell(LibraryEvent::All {
                id,
                kind,
                sort,
                list: Err(refusal),
            }),
            LibraryRequest::Places { id } => self.tell(LibraryEvent::Places {
                id,
                places: Err(refusal),
            }),
            LibraryRequest::Picture { id, picture, .. } => self.tell(LibraryEvent::Picture {
                id,
                picture,
                image: Err(refusal),
            }),
            LibraryRequest::Episodes { id, show } => self.tell(LibraryEvent::Episodes {
                id,
                show,
                episodes: Err(refusal),
            }),
            LibraryRequest::Details { id, item } => self.tell(LibraryEvent::Details {
                id,
                item,
                details: Err(refusal),
            }),
            LibraryRequest::FileInfo { id, item } => self.tell(LibraryEvent::FileInfo {
                id,
                item,
                info: Err(refusal),
            }),
            LibraryRequest::Artwork { item } => self.tell(LibraryEvent::Artwork {
                item,
                choices: Err(refusal),
            }),
            LibraryRequest::Explore { id, list } => self.tell(LibraryEvent::Explore {
                id,
                list,
                explore: Err(ExploreError::Library(refusal)),
            }),
            LibraryRequest::ExploreDetails { id, kind, tmdb_id } => {
                self.tell(LibraryEvent::ExploreDetails {
                    id,
                    kind,
                    tmdb_id,
                    details: Err(ExploreError::Library(refusal)),
                })
            }
            LibraryRequest::Search { id, .. } => self.tell(LibraryEvent::Search {
                id,
                results: Err(refusal),
            }),
            LibraryRequest::RequestTitle { id, kind, tmdb_id } => {
                self.tell(super::arr::refused(id, kind, tmdb_id, refusal))
            }
            LibraryRequest::RequestSeasons { id, tmdb_id, .. } => {
                self.tell(super::arr::refused(id, Kind::Shows, tmdb_id, refusal))
            }
            LibraryRequest::ArrHookPreview { .. }
            | LibraryRequest::ArrHookInstall { .. }
            | LibraryRequest::ArrHookRemove { .. } => {
                if let Some(e) = super::arr::hook_refused(&request, refusal) {
                    self.tell(e);
                }
            }
            LibraryRequest::ArrTitleState { .. } | LibraryRequest::ArrChoices { .. } => {
                if let Some(e) = super::arr::state_refused(&request, refusal) {
                    self.tell(e);
                }
            }
            LibraryRequest::Play { session, item } => (self.notify)(LibraryNote::Resolved {
                session,
                item,
                found: Err(refusal),
            }),
            LibraryRequest::SetWatched { .. }
            | LibraryRequest::ClearResume { .. }
            | LibraryRequest::Remove { .. }
            | LibraryRequest::SetSeasonWatched { .. }
            | LibraryRequest::RemoveSeason { .. }
            | LibraryRequest::SetArtwork { .. }
            | LibraryRequest::ResetArtwork
            | LibraryRequest::CheckStore
            | LibraryRequest::RepairStore
            | LibraryRequest::Scan
            | LibraryRequest::SetPlace { .. }
            | LibraryRequest::ArrStatus { .. } => {
                self.tell(LibraryEvent::Refused { request, refusal })
            }
        }
    }

    /// The title an item is matched to: its group, the title's id here, its kind and its
    /// TMDB id. An item not matched: [`NotYet::Details`].
    fn title_of(
        &self,
        lib: &mut Library,
        item: tern_api::library::ItemId,
    ) -> Result<
        (
            tern_library::store::meta::GroupId,
            i64,
            tern_library::store::meta::TitleKind,
            i64,
        ),
        LibraryError,
    > {
        let group = match conv::show_of_item(item) {
            Some(g) => g,
            None => {
                let file = conv::file_id(item).ok_or(LibraryError::NoSuchItem)?;
                let (stored, _) = lib
                    .item(file)
                    .map_err(|e| conv::error(&e))?
                    .ok_or(LibraryError::NoSuchItem)?;
                stored
                    .group
                    .map(|(g, _)| g)
                    .ok_or(LibraryError::NotYet(tern_api::library::NotYet::Details))?
            }
        };
        let (title, kind, tmdb) = lib
            .title_ref_of_group(group)
            .map_err(|e| conv::error(&e))?
            .ok_or(LibraryError::NotYet(tern_api::library::NotYet::Details))?;
        Ok((group, title, kind, tmdb))
    }

    /// An item taken out of the library: its files' rows dropped (the files are never
    /// touched; a later scan adds them again), then the rows and lists said to have changed.
    fn remove(&self, lib: &mut Library, item: tern_api::library::ItemId) {
        let r = LibraryRequest::Remove { item };
        let (files, kind) = if let Some(group) = conv::show_of_item(item) {
            match lib.files_of_group(group) {
                Ok(f) => (f, Kind::Shows),
                Err(e) => return self.refuse(r, conv::error(&e)),
            }
        } else {
            let Some(file) = conv::file_id(item) else {
                return self.refuse(r, LibraryError::NoSuchItem);
            };
            match lib.item(file) {
                Ok(Some((i, _))) => {
                    let kind = match conv::item(&i).kind() {
                        tern_api::library::ItemKind::Episode
                        | tern_api::library::ItemKind::Show => Kind::Shows,
                        tern_api::library::ItemKind::Film
                        | tern_api::library::ItemKind::Unknown => Kind::Films,
                    };
                    (vec![file], kind)
                }
                Ok(None) => (Vec::new(), Kind::Films),
                Err(e) => return self.refuse(r, conv::error(&e)),
            }
        };
        if files.is_empty() {
            return self.refuse(r, LibraryError::NoSuchItem);
        }
        // a show's files all at once, or none (never half removed)
        if let Err(e) = all_or_none(lib, &files, Library::forget_file) {
            return self.refuse(r, conv::error(&e));
        }
        log!("library: an item removed by the user (its files stay where they are)");
        self.removed(kind);
    }

    /// A media source removed: its place's files' rows dropped in one go (the files are
    /// never touched), then every kind's rows and lists said to have changed.
    fn forget_place(&self, lib: &mut Library, root: &std::path::Path, keep: bool) {
        let gone = match keep {
            true => lib.forget_place_keeping(root),
            false => lib.forget_place(root),
        };
        match gone {
            Ok(n) => {
                log!(
                    "library: {} removed as a source: {n} file(s) out of the library (the files stay where they are)",
                    root.display()
                );
                for kind in [Kind::Films, Kind::Shows] {
                    self.removed(kind);
                }
            }
            Err(e) => log!(
                "library: taking {} out of the library failed: {e}",
                root.display()
            ),
        }
    }

    /// Items of `kind` gone: its rows and its full list said to have changed.
    fn removed(&self, kind: Kind) {
        for row in Row::ALL {
            self.tell(LibraryEvent::RowChanged { row, kind });
        }
        self.tell(LibraryEvent::ListChanged { kind });
    }

    /// The episodes of a show's season on the box, or why there are none to act on.
    fn season_files(
        &self,
        lib: &mut Library,
        show: ShowId,
        season: Option<u16>,
    ) -> Result<(tern_library::store::meta::GroupId, Vec<FileId>), LibraryError> {
        let group = conv::group_of(show).ok_or(LibraryError::NoSuchItem)?;
        match lib.files_of_season(group, season) {
            Ok(f) if !f.is_empty() => Ok((group, f)),
            Ok(_) => Err(LibraryError::NoSuchItem),
            Err(e) => Err(conv::error(&e)),
        }
    }

    /// A season's episodes marked watched or not, in one transaction; then each as it is,
    /// the show's item, its resume row and its episodes said to have changed.
    fn season_watched(&self, lib: &mut Library, show: ShowId, season: Option<u16>, watched: bool) {
        let r = LibraryRequest::SetSeasonWatched {
            show,
            season,
            watched,
        };
        let (group, files) = match self.season_files(lib, show, season) {
            Ok(f) => f,
            Err(e) => return self.refuse(r, e),
        };
        let now = (self.wall)();
        if let Err(e) = all_or_none(lib, &files, |lib, f| lib.set_watched(f, watched, now)) {
            return self.refuse(r, conv::error(&e));
        }
        self.show_marked(lib, group, files);
    }

    /// Episodes of the show `group` marked: each as it is now, then the show's item, its
    /// resume row and its episodes said to have changed.
    fn show_marked(
        &self,
        lib: &mut Library,
        group: tern_library::store::meta::GroupId,
        files: Vec<FileId>,
    ) {
        for file in files {
            self.changed(lib, file, false);
        }
        if let Ok(Some(s)) = lib.show(group) {
            self.tell(LibraryEvent::ItemChanged {
                item: conv::show_item(&s),
            });
        }
        self.tell(LibraryEvent::RowChanged {
            row: Row::Resume,
            kind: Kind::Shows,
        });
        self.tell(LibraryEvent::EpisodesChanged {
            show: conv::show_id(group),
        });
    }

    /// A season taken out of the library, in one transaction (the files are never touched;
    /// a later scan adds them again); then the rows and list of shows and the show's
    /// episodes said to have changed.
    fn remove_season(&self, lib: &mut Library, show: ShowId, season: Option<u16>) {
        let r = LibraryRequest::RemoveSeason { show, season };
        let files = match self.season_files(lib, show, season) {
            Ok((_, f)) => f,
            Err(e) => return self.refuse(r, e),
        };
        if let Err(e) = all_or_none(lib, &files, Library::forget_file) {
            return self.refuse(r, conv::error(&e));
        }
        log!("library: a season removed by the user (its files stay where they are)");
        self.removed(Kind::Shows);
        self.tell(LibraryEvent::EpisodesChanged { show });
    }

    /// A user's mark on an item: done, then the item as it is and its resume row changed. On a
    /// show's item: on every episode of it on the box in one transaction, then told as a
    /// season's.
    fn mark(
        &self,
        lib: &mut Library,
        r: LibraryRequest,
        mut f: impl FnMut(&mut Library, FileId) -> tern_library::store::Result<()>,
    ) {
        let item = match &r {
            LibraryRequest::SetWatched { item, .. } | LibraryRequest::ClearResume { item } => *item,
            LibraryRequest::Remove { .. }
            | LibraryRequest::SetSeasonWatched { .. }
            | LibraryRequest::RemoveSeason { .. }
            | LibraryRequest::Artwork { .. }
            | LibraryRequest::SetArtwork { .. }
            | LibraryRequest::ResetArtwork
            | LibraryRequest::CheckStore
            | LibraryRequest::RepairStore
            | LibraryRequest::Row { .. }
            | LibraryRequest::All { .. }
            | LibraryRequest::Play { .. }
            | LibraryRequest::Scan
            | LibraryRequest::Places { .. }
            | LibraryRequest::SetPlace { .. }
            | LibraryRequest::Picture { .. }
            | LibraryRequest::Search { .. }
            | LibraryRequest::Episodes { .. }
            | LibraryRequest::Details { .. }
            | LibraryRequest::Explore { .. }
            | LibraryRequest::ExploreDetails { .. }
            | LibraryRequest::RequestTitle { .. }
            | LibraryRequest::RequestSeasons { .. }
            | LibraryRequest::ArrStatus { .. }
            | LibraryRequest::ArrHookPreview { .. }
            | LibraryRequest::ArrHookInstall { .. }
            | LibraryRequest::ArrHookRemove { .. }
            | LibraryRequest::ArrTitleState { .. }
            | LibraryRequest::ArrChoices { .. }
            | LibraryRequest::FileInfo { .. } => return,
        };
        // a show's: every episode of it on the box
        if let Some(group) = conv::show_of_item(item) {
            let files = match lib.files_of_group(group) {
                Ok(f) if !f.is_empty() => f,
                Ok(_) => return self.refuse(r, LibraryError::NoSuchItem),
                Err(e) => return self.refuse(r, conv::error(&e)),
            };
            if let Err(e) = all_or_none(lib, &files, f) {
                return self.refuse(r, conv::error(&e));
            }
            return self.show_marked(lib, group, files);
        }
        let Some(file) = conv::file_id(item) else {
            return self.refuse(r, LibraryError::NoSuchItem);
        };
        match lib.item(file) {
            Ok(Some(_)) => {}
            Ok(None) => return self.refuse(r, LibraryError::NoSuchItem),
            Err(e) => return self.refuse(r, conv::error(&e)),
        }
        if let Err(e) = f(lib, file) {
            return self.refuse(r, conv::error(&e));
        }
        self.changed(lib, file, true);
    }

    /// The item of `file` as it is now, and its resume row when `row` (it entered, left or
    /// moved in it).
    fn changed(&self, lib: &mut Library, file: FileId, row: bool) {
        let item = match lib.item(file) {
            Ok(Some((item, _))) => item,
            Ok(None) => return,
            Err(e) => return log!("library: can't read a file's state: {e}"),
        };
        self.tell_with(
            LibraryEvent::Item {
                item: conv::item(&item),
            },
            std::slice::from_ref(&item),
        );
        // another of a film's versions may stand for it now: every row of films
        if row && !item.versions.is_empty() {
            return super::fetcher::films_changed(&self.notify);
        }
        if row && let Ok(Some(k)) = lib.kind_of(file) {
            self.tell(LibraryEvent::RowChanged {
                row: Row::Resume,
                kind: conv::api_kind(k),
            });
        }
    }

    /// A record of a file played: its file found (the item it was played as, else by its
    /// path, else added to its place if a scan hasn't found it yet), the record written, the
    /// item and its row said changed.
    fn save(&mut self, lib: &mut Library, s: Save) {
        let file = match self.file_of(lib, &s) {
            Ok(Some(f)) => f,
            Ok(None) => {
                return log!(
                    "library: {} is in no place of the library: its position isn't kept",
                    s.path.display()
                );
            }
            Err(e) => return log!("library: can't find {}: {e}", s.path.display()),
        };
        let now = (self.wall)();
        let before = lib.state(file).unwrap_or_default();
        let duration = s.duration.map(ms);
        let written = match s.recording {
            Recording::Resume(at) => lib.save_progress(file, ms(at), duration, now),
            Recording::NoResume => lib.save_progress(file, 0, duration, now),
            Recording::Watched => lib
                .set_watched(file, true, now)
                .and_then(|()| match duration {
                    Some(d) => lib.save_progress(file, 0, Some(d), now),
                    None => Ok(()),
                }),
        };
        if let Err(e) = written {
            return log!(
                "library: can't keep where {} stopped: {e}",
                s.path.display()
            );
        }
        let after = lib.state(file).unwrap_or_default();
        // in the resume row: a point, and not watched (a point takes the mark away)
        let in_row = |st: &tern_library::store::State| st.position_ms > 0 && !st.watched;
        let row = s.first || in_row(&before) != in_row(&after);
        self.changed(lib, file, row);
    }

    fn file_of(
        &mut self,
        lib: &mut Library,
        s: &Save,
    ) -> tern_library::store::Result<Option<FileId>> {
        if let Some(f) = s.item.and_then(conv::file_id) {
            return Ok(Some(f));
        }
        if let Some(f) = lib.file_at(&s.path)? {
            return Ok(Some(f));
        }
        let Some((place, rel)) = lib.place_of(&s.path)? else {
            return Ok(None);
        };
        let Ok(st) = self.source.stat(&s.path) else {
            return Ok(None);
        };
        // a row whose file isn't at its path any more may be this one, moved: only a file
        // that is surely not there (any other answer keeps the row as it is)
        let source = &mut self.source;
        let mut there = |p: &std::path::Path| !matches!(source.stat(p), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
        lib.adopt(
            place.id,
            &rel,
            st.size,
            st.mtime_ns,
            (self.wall)(),
            &mut there,
        )
    }
}

/// The store's order for `sort` of `kind`; by rating, not yet while no ratings of the kind
/// were fetched.
fn order(
    lib: &mut Library,
    kind: Kind,
    sort: Sort,
) -> Result<tern_library::store::Order, LibraryError> {
    if sort == Sort::Rating
        && !lib
            .ratings_kept(conv::title_kind(kind))
            .map_err(|e| conv::error(&e))?
    {
        return Err(LibraryError::NotYet(NotYet::Ratings));
    }
    Ok(conv::order(sort))
}

/// `step` on each of `files` in one transaction: all of them done, or none (the first
/// failure rolls back what was done before it).
pub(super) fn all_or_none(
    lib: &mut Library,
    files: &[FileId],
    mut step: impl FnMut(&mut Library, FileId) -> tern_library::store::Result<()>,
) -> tern_library::store::Result<()> {
    lib.transaction(|lib| {
        for file in files {
            step(lib, *file)?;
        }
        Ok(())
    })
}

fn ms(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

/// The show's own item and its seasons on the box, each with its episodes in order; and the
/// episodes as the store has them (their files go with the answer, for the loop).
fn show_episodes(
    lib: &mut Library,
    show: ShowId,
) -> Result<(Box<ShowEpisodes>, Vec<tern_library::store::Item>), LibraryError> {
    let group = conv::group_of(show).ok_or(LibraryError::NoSuchItem)?;
    let error = |e| conv::error(&e);
    let entry = lib
        .show(group)
        .map_err(error)?
        .ok_or(LibraryError::NoSuchItem)?;
    let eps = lib.episodes_of(group).map_err(error)?;
    if eps.is_empty() {
        return Err(LibraryError::NoSuchItem);
    }
    let named = match lib.title_of_group(group).map_err(error)? {
        Some(t) => lib.seasons_of(t).map_err(error)?,
        None => Vec::new(),
    };
    let mut seasons: Vec<Season> = Vec::new();
    for e in &eps {
        let number = match &e.what {
            tern_library::recognise::Recognised::Episode(ep) => ep.season,
            tern_library::recognise::Recognised::Film(_)
            | tern_library::recognise::Recognised::Unknown { .. } => None,
        };
        if seasons.last().is_none_or(|s| s.number != number) {
            let meta = named.iter().find(|m| Some(m.number) == number);
            seasons.push(Season {
                number,
                name: meta.and_then(|m| m.name.clone()),
                poster: meta.and_then(|m| m.poster).map(conv::picture_id),
                episodes: Vec::new(),
            });
        }
        if let Some(s) = seasons.last_mut() {
            s.episodes.push(conv::item(e));
        }
    }
    let item = conv::show_item(&entry);
    Ok((Box::new(ShowEpisodes { item, seasons }), eps))
}

/// An item's file and resume point, for a `Play`; or why it can't be played.
pub(super) fn resolve(lib: &mut Library, item: ItemId) -> Result<(PathBuf, Item), LibraryError> {
    if let Some(group) = conv::show_of_item(item) {
        return next_episode(lib, group);
    }
    if let Some(tmdb) = conv::collection_of_item(item) {
        let film = lib
            .collection_pick(tmdb)
            .map_err(|e| conv::error(&e))?
            .ok_or(LibraryError::NoSuchItem)?;
        return resolve(lib, conv::item_id(film.file));
    }
    let file = conv::file_id(item).ok_or(LibraryError::NoSuchItem)?;
    match lib.item(file) {
        Ok(Some((_, true))) => Err(LibraryError::Missing),
        Ok(Some((i, false))) => {
            let api: Item = conv::item(&i);
            Ok((i.path, api))
        }
        Ok(None) => Err(LibraryError::NoSuchItem),
        Err(e) => Err(conv::error(&e)),
    }
}

/// A show's next episode on the box: the one in progress (the last played), else the first
/// not watched, else the first; its file and item.
fn next_episode(
    lib: &mut Library,
    group: tern_library::store::meta::GroupId,
) -> Result<(PathBuf, Item), LibraryError> {
    let eps = lib.episodes_of(group).map_err(|e| conv::error(&e))?;
    let started = eps
        .iter()
        .filter(|e| e.state.position_ms > 0 && !e.state.watched)
        .max_by_key(|e| e.state.last_played.unwrap_or(0));
    let pick = started
        .or_else(|| eps.iter().find(|e| !e.state.watched))
        .or_else(|| eps.first())
        .ok_or(LibraryError::NoSuchItem)?;
    Ok((pick.path.clone(), conv::item(pick)))
}

/// The films of a row's or a list's entries (their files go with it, for the loop).
fn films_of(entries: &[tern_library::store::films::Entry]) -> Vec<tern_library::store::Item> {
    entries
        .iter()
        .filter_map(|e| match e {
            tern_library::store::films::Entry::Film(i) => Some((**i).clone()),
            tern_library::store::films::Entry::Collection(_) => None,
        })
        .collect()
}

/// Every kind (for the changes a scan makes).
pub(super) const KINDS: [Kind; 2] = [Kind::Films, Kind::Shows];
