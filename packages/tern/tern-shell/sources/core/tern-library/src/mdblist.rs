// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! MDBList's API (docs/decisions/0013-the-library.md, step 3; what is known of it:
//! docs/logs/2026-12-17-ratings-discover-research.md, section B): the requests the library
//! makes, and their answers read into the store's records.
//!
//! - **The key** goes in the query (`apikey`), never in a log ([`crate::tmdb::http::Request`]'s
//!   `redacted` leaves it out); only TMDB ids, a date window and a sort's name are sent.
//! - **Ratings** by TMDB id: [`batch`] (`POST /tmdb/movie` or `/tmdb/show`, `{"ids":[…]}`, at
//!   most [`BATCH`] ids), or one title ([`single`], `GET /tmdb/movie/{id}`) where a batch is
//!   refused.
//! - **The catalogue** ([`catalog`], `GET /catalog/movie` or `/catalog/show`): films released
//!   (shows first aired) in a window, sorted by a score, with every source's ratings appended
//!   (`ratings_all`).
//!
//! **Read tolerantly** ([`read_rated`], [`read_catalog`]): MDBList's answers are known from
//! its schema and an old documentation's examples only. A rating is `{"source", "value",
//! "score", "votes"}`; the sources kept are `imdb` (0 to 10), `tomatoes` (the critics, 0 to
//! 100) and the audience's, whose name isn't settled (`popcorn`, `tomatoesaudience` or
//! `audience` are all taken). A number may come as a string (`"7.4"`, `"93%"`, `"1,234"`;
//! `"N/A"` is none); a source missing, or present with nulls, is none; an id may be a number
//! or a string; anything else is ignored. The sources' names an answer carried are kept
//! ([`Read::sources`]) for the journal, to settle the unverified names on the box.

use std::collections::BTreeSet;

use tern_core::json::{self, Value};
use tern_core::prefs::RatingSource;

use crate::store::meta::TitleKind;
use crate::store::ratings::{RatingsRecord, ScoreRecord};
use crate::tmdb::api::ReadError;
use crate::tmdb::http::{MDBLIST_HOST, Request, query};

/// The most ids a batch carries (MDBList's `maxItems`).
pub const BATCH: usize = 200;
/// The most films the catalogue is asked for at once (its own maximum).
pub const CATALOG_LIMIT: u16 = 100;
/// The most source names kept from one answer, each at most this long.
const MAX_SOURCES: usize = 32;
const MAX_SOURCE_LEN: usize = 32;

/// MDBList's key.
#[derive(Clone, PartialEq, Eq)]
pub struct Key(String);

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(…)")
    }
}

impl Key {
    /// The key; none for an empty one.
    pub fn parse(key: &str) -> Option<Key> {
        let k = key.trim();
        (!k.is_empty()).then(|| Key(k.to_string()))
    }
}

fn kind_path(kind: TitleKind) -> &'static str {
    match kind {
        TitleKind::Film => "movie",
        TitleKind::Show => "show",
    }
}

fn get(key: &Key, path: &str, params: &[(&str, &str)]) -> Request {
    let mut all = params.to_vec();
    all.push(("apikey", key.0.as_str()));
    Request {
        host: MDBLIST_HOST,
        target: query(path, &all),
        bearer: None,
        api_key: None,
        accept: "application/json",
        body: None,
    }
}

/// The ratings of up to [`BATCH`] titles of `kind` by their TMDB ids (more are left out).
pub fn batch(key: &Key, kind: TitleKind, ids: &[i64]) -> Request {
    let list: Vec<String> = ids.iter().take(BATCH).map(i64::to_string).collect();
    let body = format!("{{\"ids\":[{}]}}", list.join(","));
    Request {
        body: Some(body.into_bytes()),
        ..get(key, &format!("/tmdb/{}", kind_path(kind)), &[])
    }
}

/// One title's ratings by its TMDB id.
pub fn single(key: &Key, kind: TitleKind, id: i64) -> Request {
    get(key, &format!("/tmdb/{}/{id}", kind_path(kind)), &[])
}

/// The catalogue's sort for a source.
pub fn sort_of(source: RatingSource) -> &'static str {
    match source {
        RatingSource::Imdb => "imdbrating",
        RatingSource::RtCritics => "rtomatoes",
        RatingSource::RtAudience => "rtaudience",
    }
}

/// Titles of `kind` released (a show: first aired) from `from` (none: ever) to `to`
/// (`YYYY-MM-DD`), the best by `source` first, every source's ratings appended.
pub fn catalog(
    key: &Key,
    kind: TitleKind,
    from: Option<&str>,
    to: &str,
    source: RatingSource,
) -> Request {
    let limit = CATALOG_LIMIT.to_string();
    let mut p: Vec<(&str, &str)> = Vec::new();
    if let Some(f) = from {
        p.push(("released_from", f));
    }
    p.extend([
        ("released_to", to),
        ("sort", sort_of(source)),
        ("sort_order", "desc"),
        ("append_to_response", "ratings_all"),
        ("limit", limit.as_str()),
    ]);
    get(key, &format!("/catalog/{}", kind_path(kind)), &p)
}

/// A title's ratings as an answer gave them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rated {
    pub tmdb: i64,
    pub ratings: RatingsRecord,
    /// The title and year the catalogue gives (none from the ratings' answers).
    pub title: Option<String>,
    pub year: Option<u16>,
}

/// An answer read: its titles, and the rating sources' names it carried.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Read {
    pub titles: Vec<Rated>,
    pub sources: BTreeSet<String>,
}

fn parse(body: &[u8]) -> Result<Value, ReadError> {
    json::parse(body).map_err(ReadError::Json)
}

/// A number, or a string of one (`"7.4"`, `"93%"`, `"1,234"`); none for anything else.
fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => Some(*n).filter(|n| n.is_finite()),
        Value::String(s) => {
            let t: String = s
                .trim()
                .trim_end_matches('%')
                .chars()
                .filter(|c| *c != ',')
                .collect();
            t.parse::<f64>().ok().filter(|n| n.is_finite())
        }
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    }
}

/// A whole TMDB id, from a number or a string.
fn id(v: &Value) -> Option<i64> {
    let n = number(v)?;
    (n.fract() == 0.0 && n > 0.0 && n < 9.0e15).then_some(n as i64)
}

/// `n` rounded to the scale of 100, when it is on it.
fn hundred(n: f64) -> Option<u8> {
    (0.0..=100.0)
        .contains(&n)
        .then(|| n.round())
        .and_then(|r| u8::try_from(r as i64).ok())
}

/// Which kept source a name is.
fn source_of(name: &str) -> Option<RatingSource> {
    match name.to_ascii_lowercase().as_str() {
        "imdb" => Some(RatingSource::Imdb),
        "tomatoes" => Some(RatingSource::RtCritics),
        "popcorn" | "tomatoesaudience" | "audience" => Some(RatingSource::RtAudience),
        _ => None,
    }
}

/// A source's score on the scale of 100: IMDb's value is 0 to 10 (its `score` 0 to 100),
/// the others' 0 to 100.
fn scaled(source: RatingSource, value: Option<f64>, score: Option<f64>) -> Option<u8> {
    let from_value = value.and_then(|v| match source {
        RatingSource::Imdb => (0.0..=10.0)
            .contains(&v)
            .then_some(v * 10.0)
            .and_then(hundred),
        RatingSource::RtCritics | RatingSource::RtAudience => hundred(v),
    });
    from_value.or_else(|| score.and_then(hundred))
}

fn votes(v: Option<&Value>) -> Option<u32> {
    let n = number(v?)?;
    (n >= 0.0).then(|| n.min(f64::from(u32::MAX)) as u32)
}

fn set(r: &mut RatingsRecord, source: RatingSource, s: ScoreRecord) {
    let slot = match source {
        RatingSource::Imdb => &mut r.imdb,
        RatingSource::RtCritics => &mut r.rt_critics,
        RatingSource::RtAudience => &mut r.rt_audience,
    };
    // the first one given stays (a source listed twice)
    if slot.is_none() {
        *slot = Some(s);
    }
}

/// A clean source name for the journal: lower-case letters, digits and `_` only.
fn clean(name: &str) -> Option<String> {
    let n = name.trim().to_ascii_lowercase();
    (!n.is_empty()
        && n.len() <= MAX_SOURCE_LEN
        && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
    .then_some(n)
}

/// A title's ratings, from an array of `{"source", "value", "score", "votes"}` or an object
/// of sources (each a number or such an object); the names seen added to `sources`.
fn ratings(v: Option<&Value>, sources: &mut BTreeSet<String>) -> RatingsRecord {
    let mut out = RatingsRecord::default();
    let mut one = |name: &str, e: &Value| {
        if sources.len() < MAX_SOURCES
            && let Some(n) = clean(name)
        {
            sources.insert(n);
        }
        let Some(source) = source_of(name.trim()) else {
            return;
        };
        let (value, score, count) = match e {
            Value::Object(_) => (
                e.get("value").and_then(number),
                e.get("score").and_then(number),
                votes(e.get("votes")),
            ),
            other => (number(other), None, None),
        };
        if let Some(value) = scaled(source, value, score) {
            set(
                &mut out,
                source,
                ScoreRecord {
                    value,
                    votes: count,
                },
            );
        }
    };
    match v {
        Some(Value::Array(list)) => {
            for e in list {
                if let Some(name) = e.get("source").and_then(Value::as_str) {
                    one(name, e);
                }
            }
        }
        Some(Value::Object(members)) => {
            for (name, e) in members {
                one(name, e);
            }
        }
        Some(Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) | None => {}
    }
    out
}

/// A title's TMDB id, wherever an answer puts it.
fn tmdb_of(item: &Value) -> Option<i64> {
    let ids = item.get("ids");
    ids.and_then(|i| i.get("tmdb").or_else(|| i.get("tmdbid")))
        .or_else(|| item.get("tmdb_id"))
        .or_else(|| item.get("tmdbid"))
        .and_then(id)
}

fn rated(item: &Value, sources: &mut BTreeSet<String>) -> Option<Rated> {
    let tmdb = tmdb_of(item)?;
    Some(Rated {
        tmdb,
        ratings: ratings(item.get("ratings"), sources),
        title: item
            .get("title")
            .and_then(Value::as_text)
            .map(str::to_string),
        year: item
            .get("year")
            .and_then(id)
            .and_then(|y| u16::try_from(y).ok())
            .filter(|y| (1800..=2200).contains(y)),
    })
}

/// The titles of an answer that may be a list, one title, or an object holding a list.
fn titles(v: &Value, lists: &[&str], sources: &mut BTreeSet<String>) -> Option<Vec<Rated>> {
    if let Value::Array(items) = v {
        return Some(items.iter().filter_map(|i| rated(i, sources)).collect());
    }
    for key in lists {
        if let Some(Value::Array(items)) = v.get(key) {
            return Some(items.iter().filter_map(|i| rated(i, sources)).collect());
        }
    }
    tmdb_of(v).and_then(|_| rated(v, sources)).map(|r| vec![r])
}

/// The answer to [`batch`] or [`single`]: each title with a TMDB id, with its ratings.
pub fn read_rated(body: &[u8]) -> Result<Read, ReadError> {
    let v = parse(body)?;
    let mut sources = BTreeSet::new();
    let titles = titles(&v, &["items", "results", "movies", "shows"], &mut sources)
        .ok_or(ReadError::Shape("no titles"))?;
    Ok(Read { titles, sources })
}

/// The answer to [`catalog`]: its films (shows) in its order, each with its ratings when
/// appended.
pub fn read_catalog(body: &[u8]) -> Result<Read, ReadError> {
    let v = parse(body)?;
    let mut sources = BTreeSet::new();
    let titles = titles(&v, &["movies", "shows", "items", "results"], &mut sources)
        .ok_or(ReadError::Shape("no titles"))?;
    Ok(Read { titles, sources })
}

/// The wait a `202` from the catalogue asks for in its body (`retry_after`, in seconds), at
/// most a day; none when it says none (or nothing readable).
pub fn read_retry_after(body: &[u8]) -> Option<std::time::Duration> {
    let v = parse(body).ok()?;
    let n = number(v.get("retry_after")?)?;
    (n >= 0.0).then(|| std::time::Duration::from_secs_f64(n.min(86_400.0)))
}

/// A catalogue entry whose `source` score has fewer votes than this, when its votes are
/// given, is left out of a "Top rated" list: MDBList's catalogue has no floor of its own, and
/// sorted by a score it puts titles first that few have rated (100 % from three critics).
/// IMDb's users, Rotten Tomatoes' critics (reviews), its audience.
pub fn min_votes(source: RatingSource) -> u32 {
    match source {
        RatingSource::Imdb => 500,
        RatingSource::RtCritics => 10,
        RatingSource::RtAudience => 100,
    }
}

/// The score of `source` in `r`.
pub fn score(r: &RatingsRecord, source: RatingSource) -> Option<ScoreRecord> {
    match source {
        RatingSource::Imdb => r.imdb,
        RatingSource::RtCritics => r.rt_critics,
        RatingSource::RtAudience => r.rt_audience,
    }
}

#[cfg(test)]
mod tests;
