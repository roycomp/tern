// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The fake Sonarr (the module's comment of `super`): off until a test or a demo sets it up
//! ([`FakeLibrary::set_sonarr`]), so a show's request and state stay
//! [`RequestError::NotConfigured`] by default.
//!
//! Set up, it has two shows, with invented seasons:
//! - the library's ("Harbour Lights", TMDB 900 001): season 1 monitored, its three episodes
//!   there; season 2 not monitored, none of its six there; the specials (two) neither;
//! - "Five Small Kingdoms" ([`SEASONS_PARTLY`], an Explore show): season 1 monitored and
//!   there (ten of ten); season 2 monitored, four of eight there and two downloading;
//!   seasons 3 and 4 (ten each) not monitored; the specials (three) not monitored.
//!
//! Any other Explore show it doesn't have: its seasons are TMDB's (the specials, two
//! episodes; season 1, eight). `RequestTitle` of a show adds it with every season but the
//! specials monitored (`AlreadyThere` when it has it); `RequestSeasons` adds it with those
//! seasons only, or monitors those of a show it has (never unmonitoring one), `Added` (it
//! always searches), `NoMatch` when none of them is the show's. The state follows the
//! seasons: something downloading is [`TitleState::Downloading`] (30 %, ten minutes), a file
//! [`TitleState::Downloaded`], else wanted or unmonitored.

use std::time::Duration;

use super::super::{
    ArrSeason, EpisodeCount, Kind, MAX_SEASONS, RequestError, RequestOutcome, SeasonPick,
    TitleState,
};
use super::FakeLibrary;

/// The fake Sonarr's version, as `ArrStatus` gives it once it is set up.
pub const SONARR_VERSION: &str = "4.0.0.1";
/// An Explore show the fake Sonarr has with its seasons partly there ("Five Small
/// Kingdoms": the module's comment).
pub const SEASONS_PARTLY: u64 = 920_005;
/// The library's show's TMDB id.
const LIBRARY_SHOW: u64 = 900_001;

/// The shows the fake Sonarr has when it is set up, with their seasons.
pub(super) fn sonarr_shows() -> Vec<(u64, Vec<ArrSeason>)> {
    vec![
        (
            LIBRARY_SHOW,
            vec![
                season(0, 2, 2, 0, false, 0),
                season(1, 3, 3, 3, true, 0),
                season(2, 0, 6, 0, false, 0),
            ],
        ),
        (
            SEASONS_PARTLY,
            vec![
                season(0, 0, 3, 0, false, 0),
                season(1, 10, 10, 10, true, 0),
                season(2, 8, 8, 4, true, 2),
                season(3, 0, 10, 0, false, 0),
                season(4, 0, 10, 0, false, 0),
            ],
        ),
    ]
}

/// A season as Sonarr counts it, its completeness reckoned.
fn season(
    number: u16,
    episodes: u32,
    total: u32,
    files: u32,
    monitored: bool,
    downloading: u32,
) -> ArrSeason {
    let mut s = ArrSeason {
        number,
        special: number == 0,
        episodes,
        total,
        files,
        monitored,
        downloading,
        complete: false,
    };
    reckon(&mut s);
    s
}

/// A season's `complete`, as the core reckons it.
fn reckon(s: &mut ArrSeason) {
    s.complete = if s.monitored {
        s.files >= s.episodes
    } else {
        s.files >= s.total
    };
}

/// TMDB's seasons of a show Sonarr doesn't have: none for one TMDB doesn't know.
fn tmdb_seasons(tmdb: u64) -> Vec<ArrSeason> {
    let known =
        super::explore::catalogue_title(Kind::Shows, tmdb).is_some() || tmdb == LIBRARY_SHOW;
    if !known {
        return Vec::new();
    }
    [(0, 2), (1, 8)]
        .into_iter()
        .map(|(number, n)| ArrSeason {
            number,
            special: number == 0,
            episodes: n,
            total: n,
            files: 0,
            monitored: false,
            downloading: 0,
            complete: false,
        })
        .collect()
}

/// A show's state, from its seasons.
fn state_of(seasons: &[ArrSeason]) -> TitleState {
    let files = seasons.iter().map(|s| s.files).sum::<u32>();
    let episodes = seasons.iter().map(|s| s.episodes).sum::<u32>().max(files);
    let count = Some(EpisodeCount { files, episodes });
    if seasons.iter().any(|s| s.downloading > 0) {
        TitleState::Downloading {
            percent: 30,
            eta: Some(Duration::from_secs(10 * 60)),
            episodes: count,
        }
    } else if files > 0 {
        TitleState::Downloaded { episodes: count }
    } else if seasons.iter().any(|s| s.monitored) {
        TitleState::Wanted
    } else {
        TitleState::Unmonitored
    }
}

impl FakeLibrary {
    /// The fake Sonarr set up (its two shows as the module's comment says) or not.
    pub fn set_sonarr(&mut self, on: bool) {
        self.sonarr = on.then(sonarr_shows);
    }

    /// Whether the fake Sonarr is set up.
    pub fn sonarr_on(&self) -> bool {
        self.sonarr.is_some()
    }

    /// A show's state on the fake Sonarr: `NotConfigured` while it isn't set up.
    pub(super) fn show_state(&self, tmdb: u64) -> Result<TitleState, RequestError> {
        let shows = self.sonarr.as_ref().ok_or(RequestError::NotConfigured)?;
        Ok(match shows.iter().find(|(t, _)| *t == tmdb) {
            Some((_, seasons)) => state_of(seasons),
            None => TitleState::NotThere,
        })
    }

    /// A title's seasons as `ArrTitleState` gives them: a show's Sonarr's, else TMDB's;
    /// none for a film or while Sonarr isn't set up.
    pub fn arr_seasons(&self, kind: Kind, tmdb: u64) -> Vec<ArrSeason> {
        let (Kind::Shows, Some(shows)) = (kind, self.sonarr.as_ref()) else {
            return Vec::new();
        };
        let mut seasons = match shows.iter().find(|(t, _)| *t == tmdb) {
            Some((_, seasons)) => seasons.clone(),
            None => tmdb_seasons(tmdb),
        };
        seasons.truncate(MAX_SEASONS);
        seasons
    }

    /// A show asked of the fake Sonarr: `pick` none for a `RequestTitle` (every season but
    /// the specials; `AlreadyThere` when it has the show).
    pub(super) fn request_show(
        &mut self,
        tmdb: u64,
        pick: Option<&SeasonPick>,
    ) -> Result<RequestOutcome, RequestError> {
        let shows = self.sonarr.as_mut().ok_or(RequestError::NotConfigured)?;
        let named = pick.and_then(SeasonPick::named);
        let wanted = |s: &ArrSeason| match &named {
            Some(list) => list.contains(&s.number),
            None => !s.special,
        };
        let outcome = match shows.iter_mut().find(|(t, _)| *t == tmdb) {
            Some(_) if pick.is_none() => RequestOutcome::AlreadyThere,
            Some((_, seasons)) => {
                if !seasons.iter().any(wanted) {
                    return Err(RequestError::NoMatch);
                }
                for s in seasons.iter_mut().filter(|s| wanted(s)) {
                    // monitored, never unmonitored
                    s.monitored = true;
                    s.episodes = s.total;
                    reckon(s);
                }
                RequestOutcome::Added
            }
            None => {
                let mut seasons = tmdb_seasons(tmdb);
                if seasons.is_empty() {
                    return Err(RequestError::NoMatch);
                }
                if !seasons.iter().any(wanted) {
                    return Err(RequestError::NoMatch);
                }
                for s in &mut seasons {
                    s.monitored = wanted(s);
                    reckon(s);
                }
                shows.push((tmdb, seasons));
                RequestOutcome::Added
            }
        };
        self.arr_states.retain(|(k, _)| *k != (Kind::Shows, tmdb));
        if !self.requested.contains(&(Kind::Shows, tmdb)) {
            self.requested.push((Kind::Shows, tmdb));
        }
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{LibraryEvent, LibraryRequest, QueryId};
    use super::*;
    use crate::CoreEvent;
    use crate::playback::fake::FakeSessions;

    fn ask(lib: &mut FakeLibrary, r: LibraryRequest) -> LibraryEvent {
        let mut s = FakeSessions::default();
        let out = lib.request(&r, &mut s);
        match out.into_iter().next() {
            Some(CoreEvent::Library(e)) => e,
            other => panic!("{other:?}"),
        }
    }

    fn state(lib: &mut FakeLibrary, tmdb: u64) -> (Result<TitleState, RequestError>, Vec<u16>) {
        let LibraryEvent::ArrTitleState { state, seasons, .. } = ask(
            lib,
            LibraryRequest::ArrTitleState {
                id: QueryId(9),
                kind: Kind::Shows,
                tmdb_id: tmdb,
            },
        ) else {
            panic!("no state")
        };
        let open = seasons
            .iter()
            .filter(|s| !s.complete)
            .map(|s| s.number)
            .collect();
        (state, open)
    }

    fn seasons(lib: &mut FakeLibrary, tmdb: u64, pick: SeasonPick) -> LibraryEvent {
        ask(
            lib,
            LibraryRequest::RequestSeasons {
                id: QueryId(5),
                tmdb_id: tmdb,
                seasons: pick,
            },
        )
    }

    /// Off by default: a show's state and request say Sonarr isn't set up, with no seasons.
    #[test]
    fn the_fake_sonarr_is_off_until_set_up() {
        let mut lib = FakeLibrary::new();
        assert_eq!(
            state(&mut lib, SEASONS_PARTLY),
            (Err(RequestError::NotConfigured), vec![])
        );
        let LibraryEvent::TitleRequested { kind, result, .. } =
            seasons(&mut lib, SEASONS_PARTLY, SeasonPick::All)
        else {
            panic!("no answer")
        };
        assert_eq!(
            (kind, result),
            (Kind::Shows, Err(RequestError::NotConfigured))
        );
    }

    /// A show partly there offers its seasons not complete; asking for one makes it
    /// monitored and leaves the others as they were.
    #[test]
    fn a_show_partly_there_gains_a_season() {
        let mut lib = FakeLibrary::new();
        lib.set_sonarr(true);
        let (s, open) = state(&mut lib, SEASONS_PARTLY);
        assert!(matches!(s, Ok(TitleState::Downloading { .. })), "{s:?}");
        assert_eq!(open, vec![0, 2, 3, 4]);
        let LibraryEvent::TitleRequested { result, .. } =
            seasons(&mut lib, SEASONS_PARTLY, SeasonPick::Only(vec![3, 3]))
        else {
            panic!("no answer")
        };
        assert_eq!(result, Ok(RequestOutcome::Added));
        let after = lib.arr_seasons(Kind::Shows, SEASONS_PARTLY);
        let monitored: Vec<u16> = after
            .iter()
            .filter(|s| s.monitored)
            .map(|s| s.number)
            .collect();
        assert_eq!(monitored, vec![1, 2, 3]);
        let LibraryEvent::TitleRequested { result, .. } =
            seasons(&mut lib, SEASONS_PARTLY, SeasonPick::Only(vec![9]))
        else {
            panic!("no answer")
        };
        assert_eq!(result, Err(RequestError::NoMatch));
    }

    /// A show Sonarr hasn't: TMDB's seasons, all open; added with one season, it is wanted
    /// with that season monitored only.
    #[test]
    fn a_show_not_there_is_added_with_one_season() {
        let mut lib = FakeLibrary::new();
        lib.set_sonarr(true);
        assert_eq!(
            state(&mut lib, 920_001),
            (Ok(TitleState::NotThere), vec![0, 1])
        );
        let LibraryEvent::TitleRequested { result, .. } =
            seasons(&mut lib, 920_001, SeasonPick::Only(vec![1]))
        else {
            panic!("no answer")
        };
        assert_eq!(result, Ok(RequestOutcome::Added));
        let (s, open) = state(&mut lib, 920_001);
        assert_eq!(s, Ok(TitleState::Wanted));
        assert_eq!(open, vec![0, 1]);
        let monitored: Vec<bool> = lib
            .arr_seasons(Kind::Shows, 920_001)
            .iter()
            .map(|s| s.monitored)
            .collect();
        assert_eq!(monitored, vec![false, true]);
        let LibraryEvent::TitleRequested { result, .. } = ask(
            &mut lib,
            LibraryRequest::RequestTitle {
                id: QueryId(6),
                kind: Kind::Shows,
                tmdb_id: 920_001,
            },
        ) else {
            panic!("no answer")
        };
        assert_eq!(result, Ok(RequestOutcome::AlreadyThere));
    }
}
