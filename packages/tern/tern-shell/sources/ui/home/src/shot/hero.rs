// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Shots of the heroes' buttons, Explore's above all (docs/ui/design.md, "Explore"): a title the library has or
//! hasn't, with the focus on its buttons (low) or on a poster (high), its request's states,
//! a show's seasons open over it, a title's own logo; TV's of a series that waits for its next
//! episode, the series' own screen its Details opens, and its tiles with series in both rows.

use std::time::Duration;

use tern_api::input::Key;
use tern_api::library::{PictureId, TitleState};

use super::{Shot, partly_seasons};
use crate::home::{ExploreAt, Focus, HERO_FOLLOWS_AFTER, HeroButton, Home};

/// The logo that fills its box from top to foot (`examples/shot.rs` draws it).
pub const TALL_LOGO: PictureId = PictureId(990_003);

/// What `Shot::Hero` shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeroShot {
    /// The Movies tab's hero, the focus on its Play or Resume.
    Movies,
    /// A film not in the library, the focus on Request.
    Request,
    /// The focus on a poster of Popular's (`true`) or Top rated's: a film not in the
    /// library, or (`own`) one that is, its logo as tall as its box.
    Poster { popular: bool, own: bool },
    /// A film Radarr is downloading, the focus on its button.
    Downloading,
    /// A show with a season missing, the focus on Request more; its seasons open (`true`).
    More(bool),
    /// A film not in the library with its logo, which its fuller details brought.
    Logo,
    /// TV's hero, a series waiting for its next episode, the focus on Details; or on its
    /// tile in Continue.
    Waiting { tile: bool },
    /// The series' own screen, from TV's hero's Details: waiting for its next episode, or
    /// with one to go on with.
    Series { waiting: bool },
    /// TV with four series in Continue and others recently added, one of them its hero.
    Tv(TvShot),
}

/// Where TV's focus is, for [`HeroShot::Tv`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TvShot {
    /// On the hero's Play, the rows peeking: a series recently added.
    Hero,
    /// On Continue's first tile, or on Recently added's (`recent`); OK on it (`opened`).
    Tile { recent: bool, opened: bool },
}

/// TV with series in both rows: Continue's first in progress, its second watched to the next
/// episode, its third with no poster; the hero one of those recently added, all of whose
/// episodes are watched.
fn on_tv(home: &mut Home) {
    use tern_api::library::{Item, Kind, Row, ShowId, Title};
    let films = super::art_films();
    let series = |n: usize, episode: usize, name: &str| -> Option<Item> {
        let mut i = super::art_episodes(200 + 20 * n as u64, 1)
            .into_iter()
            .nth(episode)?;
        i.show = Some(ShowId(10 + n as u64));
        if let Title::Episode { show, .. } = &mut i.title {
            *show = name.to_string();
        }
        if let Some(d) = i.show_details.as_mut() {
            d.title = name.to_string();
            d.year = Some(2012 + n as u16);
            if n > 0 {
                d.overview = Some(format!(
                    "{name}: the whole series in two lines, as a listing tells it, from its first \
                     episode to its last and nothing of any one of them."
                ));
            }
        }
        // the films' pictures, for each its own
        let mut pictured = films.iter().filter_map(|f| f.artwork.as_ref()).cycle();
        i.artwork = pictured.nth(n).cloned();
        if n > 0
            && let Some(a) = i.artwork.as_mut()
        {
            a.logo = None;
        }
        Some(i)
    };
    let mut third = series(3, 6, "Orchard Nine");
    if let Some(i) = third.as_mut() {
        i.artwork = None;
    }
    let next = [
        super::art_episodes(100, 1).into_iter().nth(2),
        series(1, 4, "Salt and Signal"),
        third,
        series(4, 3, "Lamplight Row"),
    ];
    let names = [
        "The Paper Meridian",
        "Nine Tides",
        "Ferry to Ostrava",
        "Cold Harbour Radio",
        "A Loft in Winter",
    ];
    let recent = names.iter().enumerate().filter_map(|(n, name)| {
        let mut i = series(n + 5, 1, name)?;
        i.state.watched = true;
        Some(i)
    });
    let recent: Vec<Item> = recent.collect();
    let first = recent.first().map(|i| i.id);
    let next = next.into_iter().flatten().collect();
    home.rows_answered(Kind::Shows, Row::Continue, Ok(next));
    home.rows_answered(Kind::Shows, Row::RecentlyAdded, Ok(recent));
    home.tab = crate::home::Tab::Tv;
    home.content[1].hero = first;
    home.focus = Focus::Row { row: 0, col: 1 };
    home.key(Key::Left, false, Duration::ZERO);
    home.focus = Focus::Hero(HeroButton::Play);
}

/// TV with the focus on Continue's first tile, or on Recently added's, the hero that series:
/// what `Shot::Slide` brings down.
pub(super) fn on_tv_tile(home: &mut Home, recent: bool, now: Duration) {
    on_tv(home);
    home.key(Key::Down, false, now);
    if recent {
        let lead = home
            .shown()
            .and_then(|c| c.rows.first())
            .map_or(0, |r| r.lead);
        for _ in 0..lead {
            home.key(Key::Right, false, now);
        }
    }
    home.tick(now);
    home.tick(now + HERO_FOLLOWS_AFTER);
}

/// TV with one series, "Kites over Kyoto", on 29 December 2026: every episode on the box
/// watched, its ninth to come six days on (`waiting`), or its third in progress; the hero is
/// that series, the focus on its Details.
fn on_series(home: &mut Home, waiting: bool) {
    use tern_api::library::{Awaited, Date, Kind, Row};
    let today = crate::clock::Day::of(Date {
        year: 2026,
        month: 12,
        day: 29,
    });
    home.set_today(Some(crate::clock::Today::at(
        today.0 * 86_400,
        std::sync::Arc::default(),
    )));
    let mut episodes = super::art_episodes(100, 1);
    let newest = episodes.last().cloned();
    let up = if waiting {
        let mut last = episodes.pop();
        if let Some(i) = last.as_mut() {
            i.state.watched = true;
            i.state.resume = None;
            if let Some(d) = i.show_details.as_mut() {
                d.awaited = Some(Box::new(Awaited {
                    season: 1,
                    episode: 9,
                    name: Some("The Long Way Down".to_string()),
                    date: Date {
                        year: 2027,
                        month: 1,
                        day: 4,
                    },
                    at: None,
                }));
            }
        }
        last
    } else {
        episodes.into_iter().find(|e| e.state.resume.is_some())
    };
    let id = up.as_ref().map(|i| i.id);
    home.rows_answered(Kind::Shows, Row::Continue, Ok(up.into_iter().collect()));
    // others beside it, each a series of its own
    let others = super::art_films().into_iter().take(6).map(|mut i| {
        i.state = tern_api::library::UserState::default();
        i
    });
    let recent = newest.filter(|_| !waiting).into_iter().chain(others);
    home.rows_answered(Kind::Shows, Row::RecentlyAdded, Ok(recent.collect()));
    home.tab = crate::home::Tab::Tv;
    home.content[1].hero = id;
    // the row at its start, Continue's window whole
    home.focus = Focus::Row { row: 0, col: 1 };
    home.key(Key::Left, false, Duration::ZERO);
    home.focus = Focus::Hero(HeroButton::Details);
}

/// Explore's Popular, the focus on its first poster (a film not in the library), its state
/// known: what `Shot::Slide` brings down.
pub(super) fn poster(home: &mut Home, now: Duration) {
    super::explore(
        home,
        &super::art_films(),
        &[Key::Down, Key::Down, Key::Down],
        now,
    );
    let at = HeroShot::Poster {
        popular: true,
        own: false,
    };
    at.show(home, now);
    super::explored_details(home);
}

impl HeroShot {
    /// `hero-<name>`.
    pub fn parse(s: &str) -> Option<HeroShot> {
        let poster = |popular, own| HeroShot::Poster { popular, own };
        let tv = |recent, opened| HeroShot::Tv(TvShot::Tile { recent, opened });
        Some(match s.strip_prefix("hero-")? {
            "movies" => HeroShot::Movies,
            "request" => HeroShot::Request,
            "popular" => poster(true, false),
            "popular-own" => poster(true, true),
            "top" => poster(false, false),
            "top-own" => poster(false, true),
            "downloading" => HeroShot::Downloading,
            "more" => HeroShot::More(false),
            "seasons" => HeroShot::More(true),
            "logo" => HeroShot::Logo,
            "waiting" => HeroShot::Waiting { tile: false },
            "waiting-tile" => HeroShot::Waiting { tile: true },
            "series" => HeroShot::Series { waiting: false },
            "series-waiting" => HeroShot::Series { waiting: true },
            "tv" => HeroShot::Tv(TvShot::Hero),
            "tv-continue" => tv(false, false),
            "tv-continue-opened" => tv(false, true),
            "tv-recent" => tv(true, false),
            "tv-recent-opened" => tv(true, true),
            _ => return None,
        })
    }

    /// The scene it is in.
    pub fn scene(self) -> Shot {
        match self {
            HeroShot::Movies => Shot::ArtHero,
            HeroShot::More(_) => Shot::ExploreTv,
            HeroShot::Request
            | HeroShot::Poster { .. }
            | HeroShot::Downloading
            | HeroShot::Logo => Shot::Explore,
            HeroShot::Waiting { .. } | HeroShot::Series { .. } | HeroShot::Tv(_) => Shot::ArtTv,
        }
    }

    /// The focus moved, the hero's title answered.
    pub fn show(self, home: &mut Home, now: Duration) {
        if let HeroShot::Waiting { tile } = self {
            on_series(home, true);
            if tile {
                home.key(Key::Down, false, now);
            }
            return;
        }
        if let HeroShot::Series { waiting } = self {
            on_series(home, waiting);
            home.key(Key::Select, false, now);
            if waiting {
                // its one season on the box, all of it watched
                let mut seasons = super::art_seasons();
                seasons.truncate(1);
                for e in seasons.iter_mut().flat_map(|s| &mut s.episodes) {
                    e.state.watched = true;
                    e.state.resume = None;
                }
                let item = super::art_show();
                let answer = tern_api::library::ShowEpisodes { item, seasons };
                home.episodes_answered(super::SHOW, Ok(Box::new(answer)), Duration::ZERO);
            } else {
                super::answer_show(home);
            }
            return;
        }
        if let HeroShot::Tv(at) = self {
            match at {
                TvShot::Hero => on_tv(home),
                TvShot::Tile { recent, opened } => {
                    on_tv_tile(home, recent, now);
                    if opened {
                        home.key(Key::Select, false, now);
                    }
                }
            }
            return;
        }
        if self == HeroShot::Movies {
            home.focus = Focus::Hero(HeroButton::Play);
            return;
        }
        // the first title of a row is not in the library, Popular's third is
        let (row, col) = match self {
            HeroShot::Poster { popular, own } => (usize::from(!popular), if own { 2 } else { 0 }),
            HeroShot::Movies
            | HeroShot::Request
            | HeroShot::Downloading
            | HeroShot::More(_)
            | HeroShot::Logo
            | HeroShot::Waiting { .. }
            | HeroShot::Series { .. }
            | HeroShot::Tv(_) => (0, 0),
        };
        if self
            == (HeroShot::Poster {
                popular: false,
                own: true,
            })
        {
            // Top rated's has none of its own: Popular's list again
            let popular = home.explore.items(0).to_vec();
            let list = home.explore.list(1);
            let answer = tern_api::library::Explore {
                items: popular,
                by: Some(tern_api::library::RatingSource::Imdb),
                refreshing: false,
            };
            home.explore_answered(list, Ok(answer));
        }
        home.focus = Focus::Explore(ExploreAt::Tile { row, col });
        let mut t = now + Duration::from_secs(2);
        home.tick(t);
        t += HERO_FOLLOWS_AFTER;
        home.tick(t);
        let e = home.explore.hero_item().cloned();
        if let Some(mut item) = e.and_then(|e| home.explore.library_item(&e).cloned())
            && let Some(art) = item.artwork.as_mut()
        {
            art.logo = Some(TALL_LOGO);
            home.item_answered(&item, t);
        }
        let state = match self {
            HeroShot::Movies
            | HeroShot::Request
            | HeroShot::Poster { .. }
            | HeroShot::Logo
            | HeroShot::Waiting { .. }
            | HeroShot::Series { .. }
            | HeroShot::Tv(_) => TitleState::NotThere,
            HeroShot::Downloading => TitleState::Downloading {
                percent: 45,
                eta: Some(Duration::from_secs(12 * 60)),
                episodes: None,
            },
            HeroShot::More(_) => TitleState::Wanted,
        };
        t += Duration::from_secs(1);
        home.tick(t);
        if let Some(e) = home.explore.hero_item().cloned() {
            home.arr_title_state(e.kind, e.tmdb_id, Ok(state), partly_seasons(), t);
        }
        match self {
            HeroShot::Request | HeroShot::Downloading => {
                home.focus = Focus::Hero(HeroButton::Play);
            }
            HeroShot::More(open) => {
                home.focus = Focus::Hero(HeroButton::More);
                if open {
                    home.key(Key::Select, false, t);
                }
            }
            HeroShot::Logo => {
                home.focus = Focus::Hero(HeroButton::Play);
                super::explored_details(home);
                // the fake core's logo for a film
                if let Some(e) = home.explore.hero_item().cloned()
                    && let Some(mut d) = home.explore.told.of(e.kind, e.tmdb_id).cloned()
                {
                    d.logo = Some(PictureId(13));
                    home.explore_details_answered(e.kind, e.tmdb_id, Ok(Box::new(d)));
                }
            }
            HeroShot::Movies
            | HeroShot::Poster { .. }
            | HeroShot::Waiting { .. }
            | HeroShot::Series { .. }
            | HeroShot::Tv(_) => {}
        }
    }
}
