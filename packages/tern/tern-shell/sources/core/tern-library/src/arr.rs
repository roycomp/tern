// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Requests to the user's own Radarr (films) and Sonarr (shows)
//! (docs/decisions/0015-requests-to-radarr-and-sonarr.md): a title not in the library asked
//! of them by its id, over their API v3 ([`http`]: HTTP to the configured host only, the key
//! in a header).
//!
//! - **A film** ([`add_film`]): Radarr's `GET /api/v3/movie/lookup/tmdb?tmdbId=<id>` (else
//!   `GET /api/v3/movie/lookup?term=tmdb:<id>`); a film with an `id` above 0 is Radarr's
//!   already. Else the quality profile (`GET /api/v3/qualityprofile`, by its name, else the
//!   first) and the root folder (`GET /api/v3/rootfolder`, by its path, else the first), and
//!   the lookup's object sent back with them, `monitored`, `minimumAvailability: released`
//!   and `addOptions.searchForMovie` (`POST /api/v3/movie`).
//! - **A show** ([`add_show`]) by its TVDB id, which TMDB gives ([`tvdb_id`]: `/3/tv/<id>/
//!   external_ids`): Sonarr's `GET /api/v3/series/lookup?term=tvdb:<id>`; a show with an `id`
//!   above 0 is Sonarr's already. Else the profile and folder as for a film, Sonarr v3's
//!   language profile (`GET /api/v3/languageprofile`'s first, when that answers: v4 has
//!   none), and the lookup's object sent back with them, `monitored`, `seasonFolder` and
//!   `addOptions` (`monitor: all`, `searchForMissingEpisodes`) (`POST /api/v3/series`).
//! - **Whether one answers** ([`status`]): `GET /api/v3/system/status`, its `appName` the
//!   service's and its `version`.
//!
//! Answers: `401` and `403` are the key refused; no connection, no answer in time, or one
//! that isn't the API's (another status, not JSON) is the instance unreachable; a `400`,
//! `409` or `422` to the add is its refusal, with its first message ([`Fail::Refused`]),
//! unless that says the title is there already ([`Outcome::AlreadyThere`]).
//!
//! Only ids leave the box (TMDB's, TVDB's) with the settings' profile and folder; never a
//! title, a path of the box or a file's name. Nothing is written anywhere on the box.
//!
//! **What they tell** (docs/decisions/0016-radarr-and-sonarr-tell-tern.md, read-only): the
//! history since the last row handled ([`history`]: `GET /api/v3/history/since?date=<time>`
//! with the title of each row, read into [`events::ArrEvent`]s), and the instance's titles
//! with its root folders ([`title_list`]: `GET /api/v3/rootfolder`, then `GET /api/v3/movie`
//! or `GET /api/v3/series`), for the titles taken out whole, which leave no history. Both
//! lists may be large: they alone are read up to [`http::LARGE_BODY`] ([`LARGE_JSON`]).
//! The titles' ids also put right what Tern matched by a name alone ([`rematch`]).
//!
//! **When the coming episodes air** ([`calendar`]): Sonarr's `GET /api/v3/calendar` from
//! [`CALENDAR_BACK`] days ago to [`CALENDAR_AHEAD`] days on, a show named by its id there.
//!
//! **A show's seasons** ([`seasons`]): a show added with some seasons only, or seasons of a
//! show Sonarr has monitored and searched for; never one unmonitored, nothing deleted.
//!
//! **A title's state there** and **the settings' choices** ([`state`]): GETs only.

pub mod events;
pub mod hook;
pub mod http;
pub mod paths;
pub mod rematch;
pub mod seasons;
pub mod state;

use tern_core::json::{self, Value};
use tern_core::prefs::ArrInstance;

use crate::tmdb::api::{Context, read_tvdb_id};
use crate::tmdb::http::{Response, Transport};
use events::{AirTime, ArrEvent, ArrTitle, Cursor};
use http::{ArrRequest, ArrTransport};

/// How much of a large list's JSON is read at most: its whole body, and values enough for
/// thousands of titles.
pub const LARGE_JSON: json::Limits = json::Limits {
    max_bytes: http::LARGE_BODY,
    max_depth: 64,
    max_values: 4_000_000,
};

/// A refusal's message is at most this many characters.
pub const MAX_MESSAGE: usize = 120;
/// A version is at most this many characters.
pub const MAX_VERSION: usize = 32;

/// Which instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Service {
    Radarr,
    Sonarr,
}

impl Service {
    /// Its name, as its `appName` gives it.
    pub fn name(self) -> &'static str {
        match self {
            Service::Radarr => "Radarr",
            Service::Sonarr => "Sonarr",
        }
    }
}

/// What a request did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Added,
    AlreadyThere,
}

/// Why a request wasn't carried out. Its `Debug` gives a refusal's message by its length
/// only (it may name a title or a path).
#[derive(Clone, PartialEq, Eq)]
pub enum Fail {
    /// No URL or key, or no profile or folder the settings name (or none at all).
    NotConfigured,
    /// No answer, none in time, or not the API's.
    Unreachable,
    /// `401` or `403`.
    KeyRefused,
    /// No title by that id.
    NoMatch,
    /// The instance's refusal, its first message ([`MAX_MESSAGE`] characters at most, no
    /// control or format character), else the status code's digits.
    Refused(String),
}

impl std::fmt::Debug for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fail::NotConfigured => f.write_str("NotConfigured"),
            Fail::Unreachable => f.write_str("Unreachable"),
            Fail::KeyRefused => f.write_str("KeyRefused"),
            Fail::NoMatch => f.write_str("NoMatch"),
            Fail::Refused(m) => write!(f, "Refused(<{} characters>)", m.chars().count()),
        }
    }
}

/// Whether an instance answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Off,
    /// Its version ([`MAX_VERSION`] characters at most).
    Connected(String),
    Unreachable,
    KeyRefused,
    /// Something answers, but not that instance.
    Invalid,
}

/// The film `tmdb` asked of Radarr (the module's comment).
pub fn add_film(t: &mut dyn ArrTransport, inst: &ArrInstance, tmdb: u64) -> Result<Outcome, Fail> {
    let film = film_lookup(t, tmdb)?;
    if existing(&film) {
        return Ok(Outcome::AlreadyThere);
    }
    let profile = quality_profile(t, &inst.quality_profile)?;
    let folder = root_folder(t, &inst.root_folder)?;
    let mut body = film;
    body.remove("id");
    body.set("qualityProfileId", number(profile));
    body.set("rootFolderPath", Value::String(folder));
    body.set("monitored", Value::Bool(true));
    body.set("minimumAvailability", Value::String("released".into()));
    body.set(
        "addOptions",
        Value::Object(vec![(
            "searchForMovie".into(),
            Value::Bool(inst.search_on_add),
        )]),
    );
    add(t, "/api/v3/movie", &body)
}

/// The show `tvdb` asked of Sonarr (the module's comment).
pub fn add_show(t: &mut dyn ArrTransport, inst: &ArrInstance, tvdb: u32) -> Result<Outcome, Fail> {
    let show = show_lookup(t, tvdb)?;
    if existing(&show) {
        return Ok(Outcome::AlreadyThere);
    }
    add_series(t, inst, show, &seasons::Pick::All)
}

/// The show `tvdb` as Sonarr's lookup gives it (with an `id` above 0 when Sonarr has it).
fn show_lookup(t: &mut dyn ArrTransport, tvdb: u32) -> Result<Value, Fail> {
    let found = json_of(&call(
        t,
        &ArrRequest::get(format!("/api/v3/series/lookup?term=tvdb%3A{tvdb}")),
    )?)?;
    pick(found, "tvdbId", u64::from(tvdb)).ok_or(Fail::NoMatch)
}

/// `show` (a lookup's, Sonarr not having it) added with the seasons `which` names
/// monitored ([`seasons`]' comment); [`Fail::NoMatch`] before anything is sent when it has
/// none of them.
fn add_series(
    t: &mut dyn ArrTransport,
    inst: &ArrInstance,
    show: Value,
    which: &seasons::Pick,
) -> Result<Outcome, Fail> {
    let mut body = show;
    if let seasons::Pick::Only(list) = which
        && !seasons::monitor_only(&mut body, list)
    {
        return Err(Fail::NoMatch);
    }
    let profile = quality_profile(t, &inst.quality_profile)?;
    let folder = root_folder(t, &inst.root_folder)?;
    let language = language_profile(t)?;
    body.remove("id");
    body.set("qualityProfileId", number(profile));
    if let Some(l) = language {
        body.set("languageProfileId", number(l));
    }
    body.set("rootFolderPath", Value::String(folder));
    body.set("monitored", Value::Bool(true));
    body.set("seasonFolder", Value::Bool(true));
    let search = (
        "searchForMissingEpisodes".to_string(),
        Value::Bool(inst.search_on_add),
    );
    let options = match which {
        // seasons to come monitored too (what "All" promises; v3 has no such field and
        // ignores it)
        seasons::Pick::All => {
            body.set("monitorNewItems", Value::String("all".into()));
            vec![("monitor".into(), Value::String("all".into())), search]
        }
        // the seasons' own flags: episodes follow them (Sonarr's options of old, which v3
        // and v4 both take), seasons to come not monitored
        seasons::Pick::Only(_) => {
            body.set("monitorNewItems", Value::String("none".into()));
            vec![
                ("ignoreEpisodesWithFiles".into(), Value::Bool(false)),
                ("ignoreEpisodesWithoutFiles".into(), Value::Bool(false)),
                search,
            ]
        }
    };
    body.set("addOptions", Value::Object(options));
    add(t, "/api/v3/series", &body)
}

/// A show's TVDB id, asked of TMDB by its TMDB id: [`Fail::NoMatch`] when TMDB has none,
/// [`Fail::Unreachable`] when TMDB can't be asked.
pub fn tvdb_id(t: &mut dyn Transport, ctx: &Context, tmdb: u64) -> Result<u32, Fail> {
    let resp = t
        .get(&ctx.tv_external_ids(tmdb))
        .map_err(|_| Fail::Unreachable)?;
    match resp.status {
        200 => read_tvdb_id(&resp.body).ok_or(Fail::NoMatch),
        404 => Err(Fail::NoMatch),
        _ => Err(Fail::Unreachable),
    }
}

/// A show's TMDB id, asked of TMDB by its TVDB id (`/3/find/<id>?external_source=tvdb_id`):
/// [`Fail::NoMatch`] when TMDB has none, [`Fail::Unreachable`] when TMDB can't be asked.
pub fn tmdb_of_tvdb(t: &mut dyn Transport, ctx: &Context, tvdb: u32) -> Result<u32, Fail> {
    use crate::store::meta::TitleKind;
    let resp = t.get(&ctx.find_tvdb(tvdb)).map_err(|_| Fail::Unreachable)?;
    if resp.status != 200 {
        return Err(Fail::Unreachable);
    }
    match crate::tmdb::api::read_find(TitleKind::Show, &resp.body) {
        Ok(Some(f)) => u32::try_from(f.id).map_err(|_| Fail::NoMatch),
        Ok(None) => Err(Fail::NoMatch),
        Err(_) => Err(Fail::Unreachable),
    }
}

/// Whether `service` answers there with its key: its version.
pub fn status(t: &mut dyn ArrTransport, service: Service) -> Status {
    use crate::tmdb::http::NetError;
    let resp = match t.send(&ArrRequest::get("/api/v3/system/status")) {
        Ok(r) => r,
        Err(NetError::Connect(_) | NetError::Timeout | NetError::Io(_)) => {
            return Status::Unreachable;
        }
        Err(_) => return Status::Invalid,
    };
    if matches!(resp.status, 401 | 403) {
        return Status::KeyRefused;
    }
    let Ok(v) = json_of(&resp) else {
        return Status::Invalid;
    };
    if let Some(app) = v.get("appName").and_then(Value::as_text)
        && !app.eq_ignore_ascii_case(service.name())
    {
        return Status::Invalid;
    }
    match v.get("version").and_then(Value::as_text) {
        Some(version) => Status::Connected(clean(version, MAX_VERSION)),
        None => Status::Invalid,
    }
}

/// The history's events after `since` (the module's comment), and where it is read to now
/// (none: nothing newer).
pub fn history(
    t: &mut dyn ArrTransport,
    service: Service,
    since: &Cursor,
) -> Result<(Vec<ArrEvent>, Option<Cursor>), Fail> {
    if !events::valid_date(&since.date) {
        return Err(Fail::NotConfigured);
    }
    let with = match service {
        Service::Radarr => "includeMovie=true",
        Service::Sonarr => "includeSeries=true&includeEpisode=false",
    };
    let target = format!(
        "/api/v3/history/since?date={}&{with}",
        query_value(&since.date)
    );
    let rows = large_json_of(&call(t, &ArrRequest::large(target))?)?;
    if !matches!(rows, Value::Array(_)) {
        return Err(Fail::Unreachable);
    }
    Ok(events::from_history(service, &rows, since.id))
}

/// An instance's titles and root folders.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TitleList {
    pub roots: Vec<String>,
    pub titles: Vec<ArrTitle>,
}

/// The instance's titles and its root folders (the module's comment).
pub fn title_list(t: &mut dyn ArrTransport, service: Service) -> Result<TitleList, Fail> {
    let roots = json_of(&call(t, &ArrRequest::get("/api/v3/rootfolder"))?)?;
    if !matches!(roots, Value::Array(_)) {
        return Err(Fail::Unreachable);
    }
    let target = match service {
        Service::Radarr => "/api/v3/movie",
        Service::Sonarr => "/api/v3/series",
    };
    let list = large_json_of(&call(t, &ArrRequest::large(target))?)?;
    if !matches!(list, Value::Array(_)) {
        return Err(Fail::Unreachable);
    }
    Ok(TitleList {
        roots: events::root_folders(&roots),
        titles: events::titles_of(service, &list),
    })
}

/// The calendar is read from this many days back: an episode is waited for a week after its
/// day (`store::rows::AWAITED_LATE`).
pub const CALENDAR_BACK: i64 = 9;
/// And this many days on (a break within a season included).
pub const CALENDAR_AHEAD: i64 = 120;

/// When Sonarr's episodes air around `now` (s since the epoch), its unmonitored ones too.
pub fn calendar(t: &mut dyn ArrTransport, now: i64) -> Result<Vec<AirTime>, Fail> {
    let day = |days: i64| crate::explore::iso_day(now + days * 86_400);
    let target = format!(
        "/api/v3/calendar?start={}&end={}&unmonitored=true",
        day(-CALENDAR_BACK),
        day(CALENDAR_AHEAD)
    );
    let list = large_json_of(&call(t, &ArrRequest::large(target))?)?;
    if !matches!(list, Value::Array(_)) {
        return Err(Fail::Unreachable);
    }
    Ok(events::air_times(&list))
}

/// `v` for a query: every byte but letters, digits, `-`, `.`, `_` and `~` percent-encoded.
fn query_value(v: &str) -> String {
    let mut out = String::new();
    for b in v.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A `2xx` answer's JSON within [`LARGE_JSON`].
fn large_json_of(resp: &Response) -> Result<Value, Fail> {
    if !(200..300).contains(&resp.status) {
        return Err(Fail::Unreachable);
    }
    json::parse_with(&resp.body, LARGE_JSON).map_err(|_| Fail::Unreachable)
}

/// The film from Radarr's lookups: by its TMDB id, else by the search term `tmdb:<id>`.
fn film_lookup(t: &mut dyn ArrTransport, tmdb: u64) -> Result<Value, Fail> {
    let first = call(
        t,
        &ArrRequest::get(format!("/api/v3/movie/lookup/tmdb?tmdbId={tmdb}")),
    )?;
    if (200..300).contains(&first.status)
        && let Ok(v) = json::parse(&first.body)
        && let Some(film) = pick(v, "tmdbId", tmdb)
    {
        return Ok(film);
    }
    let found = json_of(&call(
        t,
        &ArrRequest::get(format!("/api/v3/movie/lookup?term=tmdb%3A{tmdb}")),
    )?)?;
    pick(found, "tmdbId", tmdb).ok_or(Fail::NoMatch)
}

/// The quality profile's id: the one named so (any case), else the first.
fn quality_profile(t: &mut dyn ArrTransport, name: &str) -> Result<i64, Fail> {
    let list = json_of(&call(t, &ArrRequest::get("/api/v3/qualityprofile"))?)?;
    let name = name.trim().to_lowercase();
    list.items()
        .iter()
        .filter(|p| {
            name.is_empty()
                || p.get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|n| n.trim().to_lowercase() == name)
        })
        .find_map(|p| p.get("id")?.as_i64().filter(|id| *id > 0))
        .ok_or(Fail::NotConfigured)
}

/// The root folder's path: the one given (a trailing separator aside; any case when no
/// other matches exactly), else the first.
fn root_folder(t: &mut dyn ArrTransport, path: &str) -> Result<String, Fail> {
    let list = json_of(&call(t, &ArrRequest::get("/api/v3/rootfolder"))?)?;
    let bare = |p: &str| p.trim().trim_end_matches(['/', '\\']).to_string();
    let paths: Vec<&str> = list
        .items()
        .iter()
        .filter_map(|f| f.get("path")?.as_text())
        .collect();
    let wanted = bare(path);
    let found = if wanted.is_empty() {
        paths.first().copied()
    } else {
        paths
            .iter()
            .find(|p| bare(p) == wanted)
            .or_else(|| {
                paths
                    .iter()
                    .find(|p| bare(p).to_lowercase() == wanted.to_lowercase())
            })
            .copied()
    };
    found.map(str::to_string).ok_or(Fail::NotConfigured)
}

/// Sonarr v3's first language profile; none when it has none (v4) or doesn't answer so.
fn language_profile(t: &mut dyn ArrTransport) -> Result<Option<i64>, Fail> {
    let resp = call(t, &ArrRequest::get("/api/v3/languageprofile"))?;
    if resp.status != 200 {
        return Ok(None);
    }
    let Ok(list) = json::parse(&resp.body) else {
        return Ok(None);
    };
    Ok(list
        .items()
        .iter()
        .find_map(|p| p.get("id")?.as_i64().filter(|id| *id > 0)))
}

/// `body` sent to `target`: added, there already, or refused.
fn add(t: &mut dyn ArrTransport, target: &str, body: &Value) -> Result<Outcome, Fail> {
    let resp = call(t, &ArrRequest::post(target, body.to_text().into_bytes()))?;
    match resp.status {
        200..=299 => Ok(Outcome::Added),
        400 | 409 | 422 => refusal(&resp),
        _ => Err(Fail::Unreachable),
    }
}

/// What a refused add says: the title there already, or the refusal's first message.
fn refusal(resp: &Response) -> Result<Outcome, Fail> {
    let v = json::parse(&resp.body).unwrap_or(Value::Null);
    let entries: Vec<&Value> = match &v {
        Value::Array(items) => items.iter().collect(),
        Value::Object(_) => vec![&v],
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Vec::new(),
    };
    let message = |e: &Value| {
        e.get("errorMessage")
            .or_else(|| e.get("message"))
            .and_then(Value::as_text)
            .map(str::to_string)
    };
    let there = entries.iter().any(|e| {
        let code = e.get("errorCode").and_then(Value::as_str).unwrap_or("");
        let text = message(e).unwrap_or_default().to_lowercase();
        code.ends_with("ExistsValidator")
            || text.contains("already been added")
            || text.contains("already exists")
    });
    if there {
        return Ok(Outcome::AlreadyThere);
    }
    let first = entries
        .iter()
        .find_map(|e| message(e))
        .map(|m| clean(&m, MAX_MESSAGE))
        .filter(|m| !m.is_empty());
    Err(Fail::Refused(
        first.unwrap_or_else(|| resp.status.to_string()),
    ))
}

/// `req` sent: its answer, or why none came ([`Fail::Unreachable`]; `401` and `403`
/// [`Fail::KeyRefused`]).
fn call(t: &mut dyn ArrTransport, req: &ArrRequest) -> Result<Response, Fail> {
    let resp = t.send(req).map_err(|_| Fail::Unreachable)?;
    if matches!(resp.status, 401 | 403) {
        return Err(Fail::KeyRefused);
    }
    Ok(resp)
}

/// A `2xx` answer's JSON; anything else is no answer of the API's.
fn json_of(resp: &Response) -> Result<Value, Fail> {
    if !(200..300).contains(&resp.status) {
        return Err(Fail::Unreachable);
    }
    json::parse(&resp.body).map_err(|_| Fail::Unreachable)
}

/// The title among a lookup's answer (an object, or an array of them) whose `field` is `id`.
fn pick(v: Value, field: &str, id: u64) -> Option<Value> {
    let matches = |t: &Value| {
        t.get(field)
            .and_then(Value::as_i64)
            .is_some_and(|n| u64::try_from(n) == Ok(id))
    };
    match v {
        Value::Array(items) => items.into_iter().find(matches),
        Value::Object(_) if matches(&v) => Some(v),
        _ => None,
    }
}

/// Whether the instance has the title already: its `id` above 0.
fn existing(title: &Value) -> bool {
    title
        .get("id")
        .and_then(Value::as_i64)
        .is_some_and(|id| id > 0)
}

fn number(n: i64) -> Value {
    Value::Number(n as f64)
}

/// `text` without control or format characters, trimmed, at most `max` characters.
pub fn clean(text: &str, max: usize) -> String {
    let kept: String = text
        .chars()
        .filter(|c| !c.is_control() && tern_core::prefs::valid_plain(&c.to_string()))
        .collect();
    kept.trim()
        .chars()
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests;
