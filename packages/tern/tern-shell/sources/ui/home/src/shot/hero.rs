// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Shots of the heroes' buttons, Explore's above all (docs/ui/design.md, "Explore"): a title the library has or
//! hasn't, with the focus on its buttons (low) or on a poster (high), its request's states,
//! a show's seasons open over it.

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
            _ => return None,
        })
    }

    /// The scene it is in.
    pub fn scene(self) -> Shot {
        match self {
            HeroShot::Movies => Shot::ArtHero,
            HeroShot::More(_) => Shot::ExploreTv,
            HeroShot::Request | HeroShot::Poster { .. } | HeroShot::Downloading => Shot::Explore,
        }
    }

    /// The focus moved, the hero's title answered.
    pub fn show(self, home: &mut Home, now: Duration) {
        if self == HeroShot::Movies {
            home.focus = Focus::Hero(HeroButton::Play);
            return;
        }
        // the first title of a row is not in the library, Popular's third is
        let (row, col) = match self {
            HeroShot::Poster { popular, own } => (usize::from(!popular), if own { 2 } else { 0 }),
            HeroShot::Movies | HeroShot::Request | HeroShot::Downloading | HeroShot::More(_) => {
                (0, 0)
            }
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
            HeroShot::Movies | HeroShot::Request | HeroShot::Poster { .. } => TitleState::NotThere,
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
            HeroShot::Movies | HeroShot::Poster { .. } => {}
        }
    }
}
