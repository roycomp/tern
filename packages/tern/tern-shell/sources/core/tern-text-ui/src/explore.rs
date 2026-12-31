// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library screen's Explore pages (the reference use of `tern_api::library`'s Explore),
//! one for films and one for TV, alike: one list at a time, its first row the list's
//! ("Popular", "Top rated" this week, this month, this year, of all time; OK goes to the next
//! of the page's kind), then its films (shows) with their ratings.
//!
//! Keys, remote first: Up and Down move (the page keys by a page); OK on a title in the
//! library opens its actions as the library's pages do (asked by its item,
//! `LibraryRequest::Details`: a show's item, whose actions open its episodes), Play plays it
//! (a show: its next episode); OK on another title shows its details (asked of the core,
//! `LibraryRequest::ExploreDetails`); Back, Left or Exit return (from the details to the
//! list, from the list to the library's menu).
//!
//! It follows the core: an answer still loading (`ExploreError::Loading`) waits for the
//! list's `ExploreChanged`, which asks it again; a list being fetched again
//! (`Explore::refreshing`) shows what was kept meanwhile; a failure with a list kept keeps it.

use tern_api::Request;
use tern_api::input::Key;
use tern_api::library::{
    Details, Explore, ExploreError, ExploreItem, ExploreList, Item, Kind, LibraryEvent,
    LibraryRequest, QueryId, RatingSource, Window,
};

use crate::app::scroll_top;
use crate::library::{Act, library_failure, ratings_text};

/// A kind's lists, in the order OK on the first row goes through them.
pub fn lists(kind: Kind) -> [ExploreList; 5] {
    [
        ExploreList::popular(kind),
        ExploreList::top_rated(kind, Window::Week),
        ExploreList::top_rated(kind, Window::Month),
        ExploreList::top_rated(kind, Window::Year),
        ExploreList::top_rated(kind, Window::AllTime),
    ]
}

/// Where the list's answer stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    Pending,
    Ready,
    Failed(ExploreError),
}

/// A film or a show not in the library, its details asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Film {
    pub item: ExploreItem,
    pub query: QueryId,
    /// None until answered.
    pub details: Option<Result<Box<Details>, ExploreError>>,
}

/// The Explore page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExplorePage {
    pub list: ExploreList,
    pub query: QueryId,
    pub shown: Shown,
    pub items: Vec<ExploreItem>,
    /// The score "Top rated" is in the order of (none: TMDB's order).
    pub by: Option<RatingSource>,
    /// The list is being fetched again (what was kept shows).
    pub refreshing: bool,
    /// Row 0 is the list's.
    pub focus: usize,
    pub top: usize,
    /// A film's details shown over the list.
    pub film: Option<Film>,
    /// A library film's item asked, to open its actions.
    pub item_query: Option<QueryId>,
    /// Why the last thing asked failed (a library item's look-up).
    pub said: Option<String>,
}

/// What a key or an event on the Explore page leads to.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Nothing,
    Ask(Vec<Request>),
    /// Play the library's item, named for the overlay.
    Play(tern_api::library::ItemId, String),
    /// A library item's actions to open (its answer came).
    Actions(Box<Item>),
    /// Back to the library's menu.
    Leave,
}

impl ExplorePage {
    /// The page on `list`, its request under `query`.
    pub fn new(list: ExploreList, query: QueryId) -> (ExplorePage, Request) {
        let page = ExplorePage {
            list,
            query,
            shown: Shown::Pending,
            items: Vec::new(),
            by: None,
            refreshing: false,
            focus: 0,
            top: 0,
            film: None,
            item_query: None,
            said: None,
        };
        (page, LibraryRequest::Explore { id: query, list }.into())
    }

    pub fn rows(&self) -> usize {
        1 + self.items.len()
    }

    /// The focused film, if a film is focused.
    pub fn focused(&self) -> Option<&ExploreItem> {
        self.focus.checked_sub(1).and_then(|i| self.items.get(i))
    }

    fn ask(&mut self, query: QueryId) -> Step {
        self.query = query;
        Step::Ask(vec![
            LibraryRequest::Explore {
                id: query,
                list: self.list,
            }
            .into(),
        ])
    }

    /// A key, pressed (`pressed`) or held; `next` a new query id if one is needed.
    pub fn key(&mut self, key: Key, pressed: bool, next: QueryId) -> Step {
        let act = Act::of(key, pressed);
        if self.film.is_some() {
            if act == Act::Back {
                self.film = None;
            }
            return Step::Nothing;
        }
        match act {
            Act::Move(by) => {
                let rows = self.rows();
                self.focus = (self.focus as isize + by).clamp(0, rows as isize - 1) as usize;
                self.top = scroll_top(self.top, self.focus, rows);
                Step::Nothing
            }
            Act::Back => Step::Leave,
            Act::Ok | Act::Right if self.focus == 0 => {
                let lists = lists(self.list.kind());
                let at = lists.iter().position(|l| *l == self.list).unwrap_or(0);
                self.list = lists[(at + 1) % lists.len()];
                self.items.clear();
                self.shown = Shown::Pending;
                self.refreshing = false;
                self.said = None;
                self.ask(next)
            }
            Act::Ok | Act::Right => {
                let Some(item) = self.focused().cloned() else {
                    return Step::Nothing;
                };
                self.said = None;
                match item.in_library {
                    // what a library item opens: its actions
                    Some(id) => {
                        self.item_query = Some(next);
                        Step::Ask(vec![LibraryRequest::Details { id: next, item: id }.into()])
                    }
                    None => {
                        let (kind, tmdb_id) = (item.kind, item.tmdb_id);
                        self.film = Some(Film {
                            item,
                            query: next,
                            details: None,
                        });
                        Step::Ask(vec![
                            LibraryRequest::ExploreDetails {
                                id: next,
                                kind,
                                tmdb_id,
                            }
                            .into(),
                        ])
                    }
                }
            }
            Act::Play => match self.focused() {
                Some(ExploreItem {
                    in_library: Some(id),
                    title,
                    ..
                }) => Step::Play(*id, title.clone()),
                Some(_) | None => Step::Nothing,
            },
            Act::None => Step::Nothing,
        }
    }

    /// The core's news for the page; `next` a new query id if one is needed.
    pub fn event(&mut self, e: &LibraryEvent, next: QueryId) -> Step {
        match e {
            LibraryEvent::Explore { id, explore, .. } if *id == self.query => {
                match explore {
                    Ok(Explore {
                        items,
                        by,
                        refreshing,
                    }) => {
                        self.items = items.clone();
                        self.by = *by;
                        self.refreshing = *refreshing;
                        self.shown = Shown::Ready;
                    }
                    // the list's `ExploreChanged` comes when it is there
                    Err(ExploreError::Loading) => self.shown = Shown::Pending,
                    Err(e) => {
                        self.items.clear();
                        self.shown = Shown::Failed(*e);
                    }
                }
                let rows = self.rows();
                self.focus = self.focus.min(rows - 1);
                self.top = scroll_top(self.top, self.focus, rows);
                Step::Nothing
            }
            LibraryEvent::ExploreChanged { list, error } if *list == self.list => match error {
                None => self.ask(next),
                // what was kept stays; with nothing kept, why
                Some(e) => {
                    self.refreshing = false;
                    if self.items.is_empty() {
                        self.shown = Shown::Failed(*e);
                    }
                    Step::Nothing
                }
            },
            LibraryEvent::ExploreDetails { id, details, .. } => {
                if let Some(f) = self.film.as_mut().filter(|f| f.query == *id) {
                    f.details = Some(details.clone());
                }
                Step::Nothing
            }
            LibraryEvent::Details { id, details, .. } if self.item_query == Some(*id) => {
                self.item_query = None;
                match details {
                    Ok(item) => Step::Actions(Box::new(item.clone())),
                    Err(e) => {
                        self.said = Some(library_failure(e));
                        Step::Nothing
                    }
                }
            }
            // another query's answer, another list's, or not Explore's
            LibraryEvent::Explore { .. }
            | LibraryEvent::ExploreChanged { .. }
            | LibraryEvent::Details { .. }
            | LibraryEvent::Row { .. }
            | LibraryEvent::All { .. }
            | LibraryEvent::Places { .. }
            | LibraryEvent::Place { .. }
            | LibraryEvent::Item { .. }
            | LibraryEvent::RowChanged { .. }
            | LibraryEvent::ListChanged { .. }
            | LibraryEvent::Scanning { .. }
            | LibraryEvent::Scanned { .. }
            | LibraryEvent::Playing { .. }
            | LibraryEvent::Marks { .. }
            | LibraryEvent::Refused { .. }
            | LibraryEvent::Picture { .. }
            | LibraryEvent::PictureReady { .. }
            | LibraryEvent::Episodes { .. }
            | LibraryEvent::EpisodesChanged { .. }
            | LibraryEvent::Artwork { .. }
            | LibraryEvent::ItemChanged { .. }
            | LibraryEvent::ArtworkReset { .. }
            | LibraryEvent::StoreChecked { .. }
            | LibraryEvent::StoreRepairing
            | LibraryEvent::StoreRepaired { .. }
            | LibraryEvent::Matching { .. }
            | LibraryEvent::RatingsChanged { .. }
            // the text UI has no search (the GPU UI's), nor asks Radarr or Sonarr
            | LibraryEvent::Search { .. }
            | LibraryEvent::TitleRequested { .. }
            | LibraryEvent::ArrStatus { .. }
            | LibraryEvent::ArrHookPreview { .. }
            | LibraryEvent::ArrHookDone { .. }
            | LibraryEvent::ArrTitleState { .. }
            | LibraryEvent::ArrChoices { .. }
            | LibraryEvent::ArrTitleGone { .. }
            | LibraryEvent::ArrTitleChanged { .. }
            | LibraryEvent::FileInfo { .. }
            | LibraryEvent::Arrived { .. } => Step::Nothing,
        }
    }
}

// --- words ---

fn window_label(w: Window) -> &'static str {
    match w {
        Window::Week => "this week",
        Window::Month => "this month",
        Window::Year => "this year",
        Window::AllTime => "of all time",
    }
}

pub fn source_label(s: RatingSource) -> &'static str {
    match s {
        RatingSource::Imdb => "IMDb",
        RatingSource::RtCritics => "Rotten Tomatoes critics",
        RatingSource::RtAudience => "Rotten Tomatoes audience",
    }
}

/// The Explore page's name for a kind: "Explore films", "Explore TV".
pub fn explore_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Films => "Explore films",
        Kind::Shows => "Explore TV",
    }
}

/// A list's name: "Popular", "Top rated this week" (the page says films or TV).
pub fn list_label(l: ExploreList) -> String {
    match l.window() {
        None => "Popular".to_string(),
        Some(w) => format!("Top rated {}", window_label(w)),
    }
}

/// The first row's detail: how the list is ordered.
pub fn order_label(page: &ExplorePage) -> String {
    match (page.list.window(), page.by) {
        (None, _) => "The most popular first · OK: another list".to_string(),
        (Some(_), Some(by)) => format!("By {} · OK: another list", source_label(by)),
        (Some(_), None) => "By TMDB's votes (no MDBList key) · OK: another list".to_string(),
    }
}

/// A film's (show's) line: "3. Glass Harbour (2026)".
pub fn item_label(i: &ExploreItem) -> String {
    match i.year {
        Some(y) => format!("{}. {} ({y})", i.rank, i.title),
        None => format!("{}. {}", i.rank, i.title),
    }
}

/// A film's (show's) line's detail: its ratings, and whether it is in the library.
pub fn item_detail(i: &ExploreItem) -> String {
    let mut parts = Vec::new();
    if let Some(r) = ratings_text(&i.ratings) {
        parts.push(r);
    }
    if i.in_library.is_some() {
        parts.push("In the library".to_string());
    }
    parts.join(" · ")
}

/// Why a list or a film can't be shown, in words.
pub fn failure(e: &ExploreError) -> String {
    match e {
        ExploreError::Loading => "Loading…".to_string(),
        ExploreError::NoKey => "Explore needs a TMDB key (Settings › Library)".to_string(),
        ExploreError::KeyRefused => "TMDB refused the key".to_string(),
        ExploreError::Unreachable => "TMDB can't be reached: try again later".to_string(),
        ExploreError::Library(e) => library_failure(e),
    }
}

/// The page's notice: loading, a failure, nothing there.
pub fn notice(page: &ExplorePage) -> Option<String> {
    match &page.shown {
        Shown::Pending => Some("Loading…".to_string()),
        Shown::Failed(e) => Some(failure(e)),
        Shown::Ready if page.items.is_empty() => Some("Nothing here".to_string()),
        Shown::Ready => None,
    }
}

/// A show's years: "2015–2019" once it has ended, "2015–" while it runs (seasons known), the
/// first alone otherwise.
fn years(d: &Details) -> Option<String> {
    let first = d.year?;
    Some(match (d.last_year, d.seasons) {
        (Some(last), _) if last != first => format!("{first}–{last}"),
        (Some(_), _) | (None, None) => first.to_string(),
        (None, Some(_)) => format!("{first}–"),
    })
}

/// A film's or a show's details as rows: (label, detail).
pub fn film_about(f: &Film) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let d = f.details.as_ref().and_then(|d| d.as_ref().ok());
    let overview = d
        .and_then(|d| d.overview.clone())
        .or_else(|| f.item.overview.clone());
    if let Some(o) = overview {
        out.push(("Overview".to_string(), crate::library::short(&o)));
    }
    let ratings = d.map_or(f.item.ratings, |d| {
        if d.ratings.is_empty() {
            f.item.ratings
        } else {
            d.ratings
        }
    });
    if let Some(r) = ratings_text(&ratings) {
        out.push(("Ratings".to_string(), r));
    }
    let Some(d) = d else {
        return out;
    };
    let show = f.item.kind == Kind::Shows;
    let mut facts: Vec<String> = Vec::new();
    if show {
        if let Some(n) = d.seasons {
            facts.push(match n {
                1 => "1 season".to_string(),
                n => format!("{n} seasons"),
            });
        }
        if let Some(y) = years(d) {
            facts.push(y);
        }
    }
    if let Some(r) = d.runtime {
        let per = if show { " episodes" } else { "" };
        facts.push(format!("{} min{per}", r.as_secs() / 60));
    }
    if let Some(c) = &d.certification {
        facts.push(format!("Rated {c}"));
    }
    if !d.genres.is_empty() {
        facts.push(d.genres.join(", "));
    }
    if !facts.is_empty() {
        out.push(("About".to_string(), facts.join(" · ")));
    }
    if !d.cast.is_empty() {
        let names: Vec<&str> = d.cast.iter().take(4).map(|c| c.name.as_str()).collect();
        out.push(("Cast".to_string(), names.join(", ")));
    }
    if !d.directors.is_empty() {
        let by = if show { "Created by" } else { "Directed by" };
        out.push((by.to_string(), d.directors.join(", ")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tern_api::library::{ItemId, LibraryError, Ratings, Score};

    fn film(rank: u16, tmdb: u64, in_library: Option<u64>) -> ExploreItem {
        ExploreItem {
            kind: Kind::Films,
            tmdb_id: tmdb,
            title: format!("Film {rank}"),
            year: Some(2026),
            overview: Some("Made up.".into()),
            poster: None,
            backdrop: None,
            ratings: Ratings {
                imdb: Some(Score {
                    value: 74,
                    votes: Some(900),
                }),
                rt_critics: None,
                rt_audience: Some(Score {
                    value: 59,
                    votes: None,
                }),
            },
            rank,
            in_library: in_library.map(ItemId),
        }
    }

    fn asked(step: &Step) -> Vec<LibraryRequest> {
        match step {
            Step::Ask(r) => r
                .iter()
                .filter_map(|r| match r {
                    Request::Library(l) => Some(l.clone()),
                    Request::Browse(_)
                    | Request::Playback(_)
                    | Request::Settings(_)
                    | Request::Power(_)
                    | Request::Sources(_)
                    | Request::Setup(_)
                    | Request::Backup(_)
                    | Request::Subtitles(_) => None,
                })
                .collect(),
            Step::Nothing | Step::Play(..) | Step::Actions(_) | Step::Leave => Vec::new(),
        }
    }

    fn answer(page: &mut ExplorePage, items: Vec<ExploreItem>) {
        let e = LibraryEvent::Explore {
            id: page.query,
            list: page.list,
            explore: Ok(Explore {
                items,
                by: Some(RatingSource::Imdb),
                refreshing: false,
            }),
        };
        page.event(&e, QueryId(999));
    }

    #[test]
    fn lists_go_round_films_open_and_back_leaves() {
        let (mut page, r) = ExplorePage::new(ExploreList::Popular, QueryId(1));
        assert!(matches!(
            r,
            Request::Library(LibraryRequest::Explore {
                id: QueryId(1),
                list: ExploreList::Popular
            })
        ));
        // loading: the list's change asks again
        page.event(
            &LibraryEvent::Explore {
                id: QueryId(1),
                list: ExploreList::Popular,
                explore: Err(ExploreError::Loading),
            },
            QueryId(2),
        );
        assert_eq!(notice(&page).as_deref(), Some("Loading…"));
        let again = page.event(
            &LibraryEvent::ExploreChanged {
                list: ExploreList::Popular,
                error: None,
            },
            QueryId(3),
        );
        assert_eq!(
            asked(&again),
            [LibraryRequest::Explore {
                id: QueryId(3),
                list: ExploreList::Popular
            }]
        );
        answer(
            &mut page,
            vec![film(1, 910_001, None), film(2, 900_101, Some(1))],
        );
        assert_eq!(notice(&page), None);
        assert_eq!(item_label(&page.items[0]), "1. Film 1 (2026)");
        assert_eq!(item_detail(&page.items[0]), "IMDb 7.4 · Audience 59%");
        assert_eq!(
            item_detail(&page.items[1]),
            "IMDb 7.4 · Audience 59% · In the library"
        );
        // OK on the list's row: the next list
        let next = page.key(Key::Select, true, QueryId(4));
        assert_eq!(page.list, ExploreList::TopRated(Window::Week));
        assert_eq!(list_label(page.list), "Top rated this week");
        assert_eq!(asked(&next).len(), 1);
        answer(
            &mut page,
            vec![film(1, 910_001, None), film(2, 900_101, Some(1))],
        );
        assert_eq!(order_label(&page), "By IMDb · OK: another list");
        // a film not in the library: its details over the list, Back returns
        page.key(Key::Down, true, QueryId(5));
        let d = page.key(Key::Select, true, QueryId(6));
        assert_eq!(
            asked(&d),
            [LibraryRequest::ExploreDetails {
                id: QueryId(6),
                kind: Kind::Films,
                tmdb_id: 910_001
            }]
        );
        let f = page.film.clone().expect("shown");
        assert_eq!(film_about(&f)[0].0, "Overview");
        page.event(
            &LibraryEvent::ExploreDetails {
                id: QueryId(6),
                kind: Kind::Films,
                tmdb_id: 910_001,
                details: Ok(Box::new(Details {
                    runtime: Some(std::time::Duration::from_secs(99 * 60)),
                    genres: vec!["Drama".into()],
                    ..Details::default()
                })),
            },
            QueryId(7),
        );
        let rows = film_about(page.film.as_ref().expect("shown"));
        assert!(rows.contains(&("About".to_string(), "99 min · Drama".to_string())));
        assert!(rows.contains(&("Ratings".to_string(), "IMDb 7.4 · Audience 59%".to_string())));
        assert_eq!(page.key(Key::Back, true, QueryId(8)), Step::Nothing);
        assert!(page.film.is_none());
        // a film in the library: its item asked, its actions opened; Play plays it
        page.key(Key::Down, true, QueryId(9));
        let d = page.key(Key::Select, true, QueryId(10));
        assert_eq!(
            asked(&d),
            [LibraryRequest::Details {
                id: QueryId(10),
                item: ItemId(1)
            }]
        );
        let failed = page.event(
            &LibraryEvent::Details {
                id: QueryId(10),
                item: ItemId(1),
                details: Err(LibraryError::NoSuchItem),
            },
            QueryId(11),
        );
        assert_eq!(failed, Step::Nothing);
        assert!(page.said.is_some());
        assert_eq!(
            page.key(Key::Play, true, QueryId(12)),
            Step::Play(ItemId(1), "Film 2".into())
        );
        // a failure with a list kept keeps it; Back leaves
        page.event(
            &LibraryEvent::ExploreChanged {
                list: page.list,
                error: Some(ExploreError::Unreachable),
            },
            QueryId(13),
        );
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.key(Key::Back, true, QueryId(14)), Step::Leave);
        assert_eq!(
            failure(&ExploreError::NoKey),
            "Explore needs a TMDB key (Settings › Library)"
        );
    }

    /// TV's page as the films': its lists go round among the shows', a show not in the
    /// library shows its seasons and years, one in the library opens as its item.
    #[test]
    fn tv_s_lists_go_round_and_a_show_opens() {
        let (mut page, _) = ExplorePage::new(ExploreList::PopularShows, QueryId(1));
        let show = |rank, tmdb, in_library: Option<u64>| ExploreItem {
            kind: Kind::Shows,
            title: format!("Show {rank}"),
            ..film(rank, tmdb, in_library)
        };
        answer(
            &mut page,
            vec![show(1, 920_001, None), show(2, 900_001, Some(1001))],
        );
        for next in [
            ExploreList::TopRatedShows(Window::Week),
            ExploreList::TopRatedShows(Window::Month),
            ExploreList::TopRatedShows(Window::Year),
            ExploreList::TopRatedShows(Window::AllTime),
            ExploreList::PopularShows,
        ] {
            page.focus = 0;
            page.key(Key::Select, true, QueryId(2));
            assert_eq!(page.list, next);
        }
        assert_eq!(
            list_label(ExploreList::TopRatedShows(Window::Year)),
            "Top rated this year"
        );
        assert_eq!(explore_label(Kind::Shows), "Explore TV");
        answer(
            &mut page,
            vec![show(1, 920_001, None), show(2, 900_001, Some(1001))],
        );
        page.key(Key::Down, true, QueryId(3));
        let d = page.key(Key::Select, true, QueryId(4));
        assert_eq!(
            asked(&d),
            [LibraryRequest::ExploreDetails {
                id: QueryId(4),
                kind: Kind::Shows,
                tmdb_id: 920_001
            }]
        );
        page.event(
            &LibraryEvent::ExploreDetails {
                id: QueryId(4),
                kind: Kind::Shows,
                tmdb_id: 920_001,
                details: Ok(Box::new(Details {
                    year: Some(2019),
                    last_year: Some(2023),
                    seasons: Some(4),
                    runtime: Some(std::time::Duration::from_secs(52 * 60)),
                    genres: vec!["Drama".into()],
                    directors: vec!["Sela March".into()],
                    ..Details::default()
                })),
            },
            QueryId(5),
        );
        let rows = film_about(page.film.as_ref().expect("shown"));
        assert!(rows.contains(&(
            "About".to_string(),
            "4 seasons · 2019–2023 · 52 min episodes · Drama".to_string()
        )));
        assert!(rows.contains(&("Created by".to_string(), "Sela March".to_string())));
        let runs = Details {
            year: Some(2026),
            seasons: Some(1),
            ..Details::default()
        };
        assert_eq!(years(&runs).as_deref(), Some("2026–"));
        assert_eq!(
            years(&Details {
                seasons: None,
                ..runs
            })
            .as_deref(),
            Some("2026")
        );
        page.key(Key::Back, true, QueryId(6));
        // the library's show: its item asked (its actions open its episodes); Play plays it
        page.key(Key::Down, true, QueryId(7));
        assert_eq!(
            asked(&page.key(Key::Select, true, QueryId(8))),
            [LibraryRequest::Details {
                id: QueryId(8),
                item: ItemId(1001)
            }]
        );
        assert_eq!(
            page.key(Key::Play, true, QueryId(9)),
            Step::Play(ItemId(1001), "Show 2".into())
        );
    }
}
