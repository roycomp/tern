// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A title's state on its instance, and what an instance offers the settings, read with GETs
//! only (docs/decisions/0015-requests-to-radarr-and-sonarr.md).
//!
//! - **A film** ([`film_state`]): Radarr's `GET /api/v3/movie?tmdbId=<id>` (an array: the
//!   film, or none). Not there: [`State::NotThere`]. With a file (`hasFile`, else a
//!   `movieFile`, else `statistics.movieFileCount` above 0): [`State::Downloaded`]. Else
//!   `GET /api/v3/queue/details?movieId=<its id>`: something there that hasn't failed is
//!   [`State::Downloading`]; else monitored is [`State::Wanted`], not [`State::Unmonitored`].
//! - **A show** ([`show_state`]) by its TVDB id: Sonarr's `GET /api/v3/series?tvdbId=<id>`,
//!   its `statistics` (`episodeFileCount` of `episodeCount`, else of `totalEpisodeCount`).
//!   Every episode there: [`State::Downloaded`] at once; else `GET /api/v3/queue/details?
//!   seriesId=<its id>`: downloading, else downloaded (some files), else wanted or
//!   unmonitored as a film.
//! - **A show's seasons** ([`show`], [`seasons_of`]): the series' `seasons` (`seasonNumber`,
//!   `monitored`, `statistics`: `episodeFileCount`, `episodeCount` (aired and monitored, or
//!   with a file), `totalEpisodeCount`), and the episodes of each in the queue read for the
//!   state (each `episodeId` once, by its `seasonNumber`; none read when every episode is
//!   there). A season is [`Season::complete`] when monitored with a file of each episode
//!   Sonarr counts, or unmonitored with a file of each it lists.
//! - **The queue's progress:** the downloads' bytes done over their size (`size`,
//!   `sizeleft`, or `sizeLeft` as later versions name it), 0 while none has a size; the time
//!   left the longest `timeleft` (`timeLeft`) given, a .NET time span (`[d.]hh:mm:ss[.f]`).
//!   A download whose `status` or `trackedDownloadState` says it failed (or was ignored) is
//!   left out: the instance searches again.
//! - **The choices** ([`choices`]): `GET /api/v3/qualityprofile` (`id`, `name`) and
//!   `GET /api/v3/rootfolder` (`path`, `freeSpace`), at most [`MAX_CHOICES`] of each, a name
//!   or a path a setting couldn't hold left out.
//!
//! Facts of the API: Radarr's `src/Radarr.Api.V3/{Movies/MovieController.cs,
//! Queue/QueueDetailsController.cs, Queue/QueueResource.cs, RootFolders/
//! RootFolderResource.cs}` and Sonarr's (v4) `src/Sonarr.Api.V3/{Series/SeriesController.cs,
//! Series/SeriesStatisticsResource.cs, Queue/*}`.

use std::time::Duration;

use tern_core::json::Value;
use tern_core::prefs::valid_plain;

use super::http::{ArrRequest, ArrTransport};
use super::{Fail, call, json_of};

/// The most quality profiles, and root folders, [`choices`] gives.
pub const MAX_CHOICES: usize = 100;

/// A show's episodes on its instance: `files` of `episodes`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Episodes {
    pub files: u32,
    pub episodes: u32,
}

/// A title's state on its instance (the module's comment).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    NotThere,
    Unmonitored,
    Wanted,
    Downloading {
        percent: u8,
        eta: Option<Duration>,
        episodes: Option<Episodes>,
    },
    Downloaded {
        episodes: Option<Episodes>,
    },
}

/// An instance's quality profiles (id, name) and root folders (path, free bytes).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choices {
    pub profiles: Vec<(u32, String)>,
    pub folders: Vec<(String, Option<u64>)>,
}

/// The film `tmdb`'s state on Radarr (the module's comment).
pub fn film_state(t: &mut dyn ArrTransport, tmdb: u64) -> Result<State, Fail> {
    let list = json_of(&call(
        t,
        &ArrRequest::get(format!("/api/v3/movie?tmdbId={tmdb}")),
    )?)?;
    if !matches!(list, Value::Array(_)) {
        return Err(Fail::Unreachable);
    }
    let Some((film, id)) = find(&list, "tmdbId", tmdb) else {
        return Ok(State::NotThere);
    };
    let statistics = film
        .get("statistics")
        .and_then(|s| s.get("movieFileCount"))
        .and_then(Value::as_i64);
    let has_file = match film.get("hasFile").and_then(Value::as_bool) {
        Some(b) => b,
        None => {
            film.get("movieFile").is_some_and(|f| !f.is_null()) || statistics.is_some_and(|n| n > 0)
        }
    };
    if has_file {
        return Ok(State::Downloaded { episodes: None });
    }
    let queue = queue(t, "movieId", id)?;
    Ok(match progress(&queue, "movieId", id) {
        Some((percent, eta)) => State::Downloading {
            percent,
            eta,
            episodes: None,
        },
        None => waiting(film),
    })
}

/// The show `tvdb`'s state on Sonarr (the module's comment).
pub fn show_state(t: &mut dyn ArrTransport, tvdb: u32) -> Result<State, Fail> {
    show(t, tvdb).map(|(state, _)| state)
}

/// The show `tvdb`'s state on Sonarr and its seasons (none when Sonarr hasn't it) (the
/// module's comment).
pub fn show(t: &mut dyn ArrTransport, tvdb: u32) -> Result<(State, Vec<Season>), Fail> {
    let list = json_of(&call(
        t,
        &ArrRequest::get(format!("/api/v3/series?tvdbId={tvdb}")),
    )?)?;
    if !matches!(list, Value::Array(_)) {
        return Err(Fail::Unreachable);
    }
    let Some((show, id)) = find(&list, "tvdbId", u64::from(tvdb)) else {
        return Ok((State::NotThere, Vec::new()));
    };
    let count = |name| {
        show.get("statistics")
            .and_then(|s| s.get(name))
            .and_then(Value::as_u32)
    };
    let files = count("episodeFileCount").unwrap_or(0);
    let episodes = count("episodeCount")
        .filter(|n| *n > 0)
        .or_else(|| count("totalEpisodeCount"))
        .unwrap_or(0)
        .max(files);
    let n = Some(Episodes { files, episodes });
    if files > 0 && files >= episodes {
        return Ok((
            State::Downloaded { episodes: n },
            seasons_of(show, None, id),
        ));
    }
    let list = queue(t, "seriesId", id)?;
    let state = match progress(&list, "seriesId", id) {
        Some((percent, eta)) => State::Downloading {
            percent,
            eta,
            episodes: n,
        },
        None if files > 0 => State::Downloaded { episodes: n },
        None => waiting(show),
    };
    Ok((state, seasons_of(show, Some(&list), id)))
}

/// A show's season on Sonarr, or TMDB's ([`Season::of_tmdb`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Season {
    /// 0: the specials.
    pub number: u16,
    /// Sonarr's `episodeCount`: aired and monitored, or with a file.
    pub episodes: u32,
    /// Its `totalEpisodeCount`: every episode, aired or not.
    pub total: u32,
    pub files: u32,
    pub monitored: bool,
    /// Episodes in the queue (failed ones left out).
    pub downloading: u32,
}

impl Season {
    /// TMDB's season of a show Sonarr hasn't: `episodes` of it, none there.
    pub fn of_tmdb(number: u16, episodes: u32) -> Season {
        Season {
            number,
            episodes,
            total: episodes,
            ..Season::default()
        }
    }

    /// Every episode of it there: monitored, a file of each aired one; not, of each listed.
    pub fn complete(&self) -> bool {
        if self.monitored {
            self.files >= self.episodes
        } else {
            self.files >= self.total
        }
    }
}

/// The most seasons read of a show.
pub const MAX_SEASONS: usize = 200;

/// `show`'s seasons in their order with their statistics, and how many episodes of each
/// `queue` (the show's, Sonarr's id `id`) holds: each episode once (by its `episodeId`),
/// failed downloads left out.
pub fn seasons_of(show: &Value, queue: Option<&Value>, id: u32) -> Vec<Season> {
    let mut queued: Vec<(u16, Option<i64>)> = Vec::new();
    for d in queue.map(Value::items).unwrap_or_default() {
        let ours = d
            .get("seriesId")
            .and_then(Value::as_i64)
            .is_none_or(|n| n == i64::from(id));
        if !ours || failed(d) {
            continue;
        }
        let season = d
            .get("seasonNumber")
            .or_else(|| d.get("episode").and_then(|e| e.get("seasonNumber")))
            .and_then(Value::as_u32)
            .and_then(|n| u16::try_from(n).ok());
        let Some(season) = season else {
            continue;
        };
        let episode = d.get("episodeId").and_then(Value::as_i64);
        if episode.is_none() || !queued.contains(&(season, episode)) {
            queued.push((season, episode));
        }
    }
    let mut out: Vec<Season> = show
        .get("seasons")
        .map(Value::items)
        .unwrap_or_default()
        .iter()
        .filter_map(|s| {
            let number = u16::try_from(s.get("seasonNumber")?.as_u32()?).ok()?;
            let count = |name| {
                s.get("statistics")
                    .and_then(|st| st.get(name))
                    .and_then(Value::as_u32)
                    .unwrap_or(0)
            };
            let files = count("episodeFileCount");
            let episodes = count("episodeCount").max(files);
            Some(Season {
                number,
                episodes,
                total: count("totalEpisodeCount").max(episodes),
                files,
                monitored: s.get("monitored").and_then(Value::as_bool) == Some(true),
                downloading: u32::try_from(queued.iter().filter(|(n, _)| *n == number).count())
                    .unwrap_or(u32::MAX),
            })
        })
        .collect();
    out.sort_by_key(|s| s.number);
    out.dedup_by_key(|s| s.number);
    out.truncate(MAX_SEASONS);
    out
}

/// The instance's quality profiles and root folders (the module's comment).
pub fn choices(t: &mut dyn ArrTransport) -> Result<Choices, Fail> {
    let profiles = json_of(&call(t, &ArrRequest::get("/api/v3/qualityprofile"))?)?;
    let folders = json_of(&call(t, &ArrRequest::get("/api/v3/rootfolder"))?)?;
    if !matches!(profiles, Value::Array(_)) || !matches!(folders, Value::Array(_)) {
        return Err(Fail::Unreachable);
    }
    let settable = |s: &str| {
        let s = s.trim();
        (!s.is_empty() && valid_plain(s)).then(|| s.to_string())
    };
    Ok(Choices {
        profiles: profiles
            .items()
            .iter()
            .filter_map(|p| {
                let id = p.get("id")?.as_u32().filter(|id| *id > 0)?;
                Some((id, settable(p.get("name")?.as_str()?)?))
            })
            .take(MAX_CHOICES)
            .collect(),
        folders: folders
            .items()
            .iter()
            .filter_map(|f| {
                let path = settable(f.get("path")?.as_str()?)?;
                let free = f
                    .get("freeSpace")
                    .and_then(Value::as_i64)
                    .and_then(|n| u64::try_from(n).ok());
                Some((path, free))
            })
            .take(MAX_CHOICES)
            .collect(),
    })
}

/// The title among `list` whose `field` is `id`, and its own id there.
fn find<'a>(list: &'a Value, field: &str, id: u64) -> Option<(&'a Value, u32)> {
    list.items().iter().find_map(|t| {
        let ours = t
            .get(field)
            .and_then(Value::as_i64)
            .is_some_and(|n| u64::try_from(n) == Ok(id));
        let own = t.get("id")?.as_u32().filter(|n| *n > 0)?;
        ours.then_some((t, own))
    })
}

/// No file and nothing downloading: wanted if monitored.
fn waiting(title: &Value) -> State {
    if title.get("monitored").and_then(Value::as_bool) == Some(false) {
        State::Unmonitored
    } else {
        State::Wanted
    }
}

/// The title's downloads in the queue (`field` its id there), as the instance lists them.
fn queue(t: &mut dyn ArrTransport, field: &str, id: u32) -> Result<Value, Fail> {
    let list = json_of(&call(
        t,
        &ArrRequest::get(format!("/api/v3/queue/details?{field}={id}")),
    )?)?;
    if !matches!(list, Value::Array(_)) {
        return Err(Fail::Unreachable);
    }
    Ok(list)
}

/// Whether a download failed or was ignored (by its `status` or `trackedDownloadState`).
fn failed(d: &Value) -> bool {
    ["status", "trackedDownloadState"].iter().any(|key| {
        d.get(key).and_then(Value::as_str).is_some_and(|s| {
            matches!(
                s.to_ascii_lowercase().as_str(),
                "failed" | "failedpending" | "ignored"
            )
        })
    })
}

/// The progress of the downloads of `list` that are the title's (`field` is `id`, or not
/// given) and haven't failed (the module's comment).
pub fn progress(list: &Value, field: &str, id: u32) -> Option<(u8, Option<Duration>)> {
    let mut any = false;
    let (mut size, mut left) = (0.0_f64, 0.0_f64);
    let mut eta: Option<Duration> = None;
    for d in list.items() {
        if d.get(field)
            .and_then(Value::as_i64)
            .is_some_and(|n| n != i64::from(id))
            || failed(d)
        {
            continue;
        }
        any = true;
        let number = |keys: &[&str]| {
            keys.iter()
                .find_map(|k| d.get(k))
                .and_then(Value::as_f64)
                .filter(|n| n.is_finite() && *n >= 0.0)
        };
        if let Some(s) = number(&["size"]) {
            size += s;
            left += number(&["sizeleft", "sizeLeft"]).unwrap_or(s).min(s);
        }
        if let Some(t) = d
            .get("timeleft")
            .or_else(|| d.get("timeLeft"))
            .and_then(Value::as_str)
            .and_then(span)
        {
            eta = Some(eta.map_or(t, |e| e.max(t)));
        }
    }
    if !any {
        return None;
    }
    let percent = if size > 0.0 {
        ((size - left) / size * 100.0).floor().clamp(0.0, 100.0) as u8
    } else {
        0
    };
    Some((percent, eta))
}

/// A .NET time span as JSON gives it (`[d.]hh:mm:ss[.fffffff]`), at its whole seconds.
pub fn span(text: &str) -> Option<Duration> {
    let text = text.trim();
    if text.starts_with('-') {
        return None;
    }
    let mut parts = text.split(':');
    let (first, minutes, seconds) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let (days, hours) = match first.split_once('.') {
        Some((d, h)) => (whole(d)?, whole(h)?),
        None => (0, whole(first)?),
    };
    let seconds = whole(seconds.split('.').next()?)?;
    let minutes = whole(minutes)?;
    if hours > 23 || minutes > 59 || seconds > 59 {
        return None;
    }
    let total = days
        .checked_mul(86_400)?
        .checked_add(hours * 3600 + minutes * 60 + seconds)?;
    Some(Duration::from_secs(total))
}

/// Digits only, as a number.
fn whole(s: &str) -> Option<u64> {
    if s.is_empty() || s.len() > 9 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

#[cfg(test)]
mod tests;
