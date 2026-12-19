// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Some seasons of a show asked of Sonarr (docs/decisions/0015-requests-to-radarr-and-sonarr.md,
//! "A show's seasons"), by the show's TVDB id: the lookup first
//! (`GET /api/v3/series/lookup?term=tvdb:<id>`, as for a whole show).
//!
//! - **A show Sonarr hasn't** ([`Pick::All`]): added as a whole show's request adds it
//!   (`addOptions.monitor: all`: every season but the specials; `monitorNewItems: all`:
//!   and those to come).
//!   [`Pick::Only`]: the lookup's `seasons` each `monitored` as picked (the specials only if
//!   picked), `monitorNewItems: none` (a season to come isn't monitored), and `addOptions`
//!   without a `monitor` (Sonarr then makes each episode follow its season's flag: its
//!   options of old, which v3 and v4 both take) with `searchForMissingEpisodes` as the
//!   setting says. None of the picked seasons the show's: [`Fail::NoMatch`], nothing sent.
//! - **A show Sonarr has** (the lookup's `id` above 0): `GET /api/v3/series/<id>`; the picked
//!   seasons ([`Pick::All`]: every one but the specials) set `monitored`, and the show too if
//!   it wasn't; for [`Pick::All`], `monitorNewItems` set `all` too where the series has the
//!   field (v4; a one-season add left it `none`); nothing else of the object changed,
//!   nothing ever set unmonitored. Only if a flag changed: `PUT /api/v3/series/<id>` with it, and `GET /api/v3/series/<id>` again,
//!   which must show those flags set (else [`Fail::Unreachable`], nothing searched). Then,
//!   when the setting says to search, `POST /api/v3/command`: `SeasonSearch` (`seriesId`,
//!   `seasonNumber`) for each season picked, at most [`SEASON_SEARCHES`] (more, or
//!   [`Pick::All`]: one `SeriesSearch`, `seriesId`). [`Outcome::Added`] when a flag changed or
//!   a search was asked; [`Outcome::AlreadyThere`] when neither.
//!
//! Never a `DELETE`. Facts of Sonarr's (v4) API: `src/Sonarr.Api.V3/Series/
//! {SeriesController.cs (UpdateSeries), SeasonResource.cs}`, `src/NzbDrone.Core/Tv/
//! {SeriesService.cs (UpdateSeries: a season's flag changed sets its episodes'),
//! EpisodeMonitoredService.cs (the options of old), RefreshEpisodeService.cs
//! (GetMonitoredStatus), MonitoringOptions.cs}` and `src/NzbDrone.Core/IndexerSearch/
//! {SeasonSearchCommand.cs, SeriesSearchCommand.cs}`.

use tern_core::json::Value;
use tern_core::prefs::ArrInstance;

use super::http::{ArrRequest, ArrTransport};
use super::{Fail, Outcome, call, existing, json_of, show_lookup};

/// The most `SeasonSearch` commands one request sends (more seasons: one `SeriesSearch`).
pub const SEASON_SEARCHES: usize = 5;

/// Which seasons of a show (the API's `SeasonPick`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    /// Every season but the specials, and those to come.
    All,
    /// These, by their numbers (0 the specials).
    Only(Vec<u16>),
}

/// Some seasons of the show `tvdb` asked of Sonarr (the module's comment).
pub fn request_seasons(
    t: &mut dyn ArrTransport,
    inst: &ArrInstance,
    tvdb: u32,
    which: &Pick,
) -> Result<Outcome, Fail> {
    let show = show_lookup(t, tvdb)?;
    if !existing(&show) {
        return super::add_series(t, inst, show, which);
    }
    let id = show
        .get("id")
        .and_then(Value::as_u32)
        .filter(|id| *id > 0)
        .ok_or(Fail::Unreachable)?;
    monitor(t, inst, id, which)
}

/// The seasons of a lookup's `show` set `monitored` as `list` picks them: whether it has any
/// of them.
pub(super) fn monitor_only(show: &mut Value, list: &[u16]) -> bool {
    let mut any = false;
    if let Some(Value::Array(seasons)) = member(show, "seasons") {
        for s in seasons.iter_mut() {
            let picked = number_of(s).is_some_and(|n| list.contains(&n));
            any |= picked;
            s.set("monitored", Value::Bool(picked));
        }
    }
    any
}

/// The picked seasons of the show Sonarr has as `id` monitored and searched for (the
/// module's comment).
fn monitor(
    t: &mut dyn ArrTransport,
    inst: &ArrInstance,
    id: u32,
    which: &Pick,
) -> Result<Outcome, Fail> {
    let target = format!("/api/v3/series/{id}");
    let mut show = series(t, &target, id)?;
    let wanted = wanted(&show, which);
    if wanted.is_empty() {
        return Err(Fail::NoMatch);
    }
    let all = matches!(which, Pick::All);
    let mut changed = set_monitored(&mut show, &wanted);
    if all {
        changed |= set_new_items(&mut show);
    }
    if changed {
        let resp = call(t, &ArrRequest::put(&target, show.to_text().into_bytes()))?;
        match resp.status {
            200..=299 => {}
            400 | 409 | 422 => return Err(refused(&resp)),
            _ => return Err(Fail::Unreachable),
        }
        // read back: the flags must be set now
        let after = series(t, &target, id)?;
        if !monitored(&after, &wanted) || (all && !new_items(&after)) {
            return Err(Fail::Unreachable);
        }
    }
    if !inst.search_on_add {
        return Ok(if changed {
            Outcome::Added
        } else {
            Outcome::AlreadyThere
        });
    }
    let n = |v: u32| Value::Number(f64::from(v));
    let name = |s: &str| ("name".to_string(), Value::String(s.into()));
    let commands: Vec<Value> = match which {
        Pick::Only(_) if wanted.len() <= SEASON_SEARCHES => wanted
            .iter()
            .map(|season| {
                Value::Object(vec![
                    name("SeasonSearch"),
                    ("seriesId".into(), n(id)),
                    ("seasonNumber".into(), n(u32::from(*season))),
                ])
            })
            .collect(),
        Pick::Only(_) | Pick::All => vec![Value::Object(vec![
            name("SeriesSearch"),
            ("seriesId".into(), n(id)),
        ])],
    };
    for c in commands {
        let resp = call(
            t,
            &ArrRequest::post("/api/v3/command", c.to_text().into_bytes()),
        )?;
        match resp.status {
            200..=299 => {}
            400 | 409 | 422 => return Err(refused(&resp)),
            _ => return Err(Fail::Unreachable),
        }
    }
    Ok(Outcome::Added)
}

/// The show Sonarr has as `id`, read at `target`.
fn series(t: &mut dyn ArrTransport, target: &str, id: u32) -> Result<Value, Fail> {
    let show = json_of(&call(t, &ArrRequest::get(target))?)?;
    let same = show
        .get("id")
        .and_then(Value::as_u32)
        .is_some_and(|n| n == id);
    if !matches!(show, Value::Object(_)) || !same {
        return Err(Fail::Unreachable);
    }
    Ok(show)
}

/// The numbers of `show`'s seasons that `which` picks, in its order.
fn wanted(show: &Value, which: &Pick) -> Vec<u16> {
    show.get("seasons")
        .map(Value::items)
        .unwrap_or_default()
        .iter()
        .filter_map(number_of)
        .filter(|n| match which {
            Pick::All => *n > 0,
            Pick::Only(list) => list.contains(n),
        })
        .collect()
}

/// The seasons `wanted` and the show set `monitored` (never a flag cleared): whether any
/// flag changed.
fn set_monitored(show: &mut Value, wanted: &[u16]) -> bool {
    let mut changed = false;
    if show.get("monitored").and_then(Value::as_bool) != Some(true) {
        show.set("monitored", Value::Bool(true));
        changed = true;
    }
    if let Some(Value::Array(seasons)) = member(show, "seasons") {
        for s in seasons.iter_mut() {
            let picked = number_of(s).is_some_and(|n| wanted.contains(&n));
            if picked && s.get("monitored").and_then(Value::as_bool) != Some(true) {
                s.set("monitored", Value::Bool(true));
                changed = true;
            }
        }
    }
    changed
}

/// The series' seasons to come monitored (`monitorNewItems: all`) where it has the field
/// (Sonarr v4; v3 has none): whether it changed.
fn set_new_items(show: &mut Value) -> bool {
    if show.get("monitorNewItems").is_none() || new_items(show) {
        return false;
    }
    show.set("monitorNewItems", Value::String("all".into()));
    true
}

/// Whether the series' seasons to come are monitored, or it has no such field (v3).
fn new_items(show: &Value) -> bool {
    match show.get("monitorNewItems") {
        None => true,
        Some(v) => v.as_str().is_some_and(|s| s.eq_ignore_ascii_case("all")),
    }
}

/// Whether the show and each season `wanted` are monitored.
fn monitored(show: &Value, wanted: &[u16]) -> bool {
    let on = |v: &Value| v.get("monitored").and_then(Value::as_bool) == Some(true);
    on(show)
        && wanted.iter().all(|w| {
            show.get("seasons")
                .map(Value::items)
                .unwrap_or_default()
                .iter()
                .any(|s| number_of(s) == Some(*w) && on(s))
        })
}

/// A season's number.
fn number_of(season: &Value) -> Option<u16> {
    season
        .get("seasonNumber")
        .and_then(Value::as_u32)
        .and_then(|n| u16::try_from(n).ok())
}

/// An object's member `key`, to change.
fn member<'a>(v: &'a mut Value, key: &str) -> Option<&'a mut Value> {
    match v {
        Value::Object(m) => m.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            None
        }
    }
}

/// A refused change or command: the instance's first message (as an add's refusal).
fn refused(resp: &crate::tmdb::http::Response) -> Fail {
    match super::refusal(resp) {
        Err(f) => f,
        Ok(_) => Fail::Refused(resp.status.to_string()),
    }
}

#[cfg(test)]
mod tests;
