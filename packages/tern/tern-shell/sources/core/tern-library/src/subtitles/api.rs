// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! OpenSubtitles.com's REST API, version 1 (docs/logs/2026-12-22-subtitle-providers.md): the
//! requests, and their answers read tolerantly (a field missing or of another type is none) and
//! within limits (at most [`MAX_ENTRIES`] subtitles an answer, texts cut at [`MAX_TEXT`]).
//!
//! - **Search** ([`search`], `GET /subtitles`): the key alone. The parameters sorted by name,
//!   in lower case and without defaults: the provider answers anything else with a redirect.
//! - **Login** ([`login`], `POST /login`): a token for a day, and the API host to use from then
//!   on, taken only when it is one of `crate::tmdb::http::HOSTS`.
//! - **Download** ([`download`], `POST /download`): a link to one file and what is left of the
//!   day's downloads. The link is taken only when it leads to the provider's own hosts over
//!   HTTPS ([`link_request`]), and is fetched without the key or the token.
//!
//! Every answer that is no success is a [`Fault`]: what it means, never its text.

use std::time::Duration;

use tern_core::json::{self, Value};

use crate::recognise::Recognised;
use crate::store::meta::TitleKind;
use crate::tmdb::http::{
    NetError, Request, Response, SUBTITLES_HOST, SUBTITLES_VIP_HOST, Service, known_url, query,
    service,
};

/// The most subtitles read from one answer (its pages hold 50).
pub const MAX_ENTRIES: usize = 100;
/// The most characters kept of a text in an answer.
const MAX_TEXT: usize = 400;
/// The longest token taken (a JWT is a few hundred characters).
const MAX_TOKEN: usize = 4096;
/// The longest title sent.
const MAX_TITLE: usize = 120;

/// The provider's key.
#[derive(Clone, PartialEq, Eq)]
pub struct Key(String);

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(…)")
    }
}

impl Key {
    /// The key; none for an empty one or one no header can hold.
    pub fn parse(key: &str) -> Option<Key> {
        let k = key.trim();
        (!k.is_empty() && k.bytes().all(|b| b.is_ascii_graphic())).then(|| Key(k.to_string()))
    }
}

/// What the film is, for the provider: ids, or a title for a film without them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Title {
    /// A film's TMDB id.
    Film { tmdb: u32 },
    /// An episode, by its show's TMDB id.
    Episode {
        show_tmdb: u32,
        season: u16,
        episode: u16,
    },
    /// A film known by its title only.
    FilmNamed { title: String, year: Option<u16> },
    /// An episode of a show known by its title only.
    EpisodeNamed {
        show: String,
        season: u16,
        episode: u16,
    },
    /// Nothing is known but the file itself: only its fingerprint finds anything.
    Unknown,
}

impl Title {
    /// What a file is, as the library recognised it, and what TMDB has it as once matched (its
    /// kind and id). An id in a name stands in for a match; an episode without its numbers, and
    /// a file not recognised, are [`Title::Unknown`]: the file's name isn't a title to send.
    pub fn of(what: &Recognised, matched: Option<(TitleKind, i64)>) -> Title {
        let id = |kind: TitleKind, named: Option<u32>| {
            matched
                .filter(|(k, _)| *k == kind)
                .and_then(|(_, id)| u32::try_from(id).ok())
                .or(named)
                .filter(|id| *id > 0)
        };
        match what {
            Recognised::Film(f) => match id(TitleKind::Film, f.ids.tmdb) {
                Some(tmdb) => Title::Film { tmdb },
                None if f.title.trim().is_empty() => Title::Unknown,
                None => Title::FilmNamed {
                    title: f.title.clone(),
                    year: f.year,
                },
            },
            Recognised::Episode(e) => {
                let (Some(season), Some(&episode)) = (e.season, e.episodes.first()) else {
                    return Title::Unknown;
                };
                match id(TitleKind::Show, e.ids.tmdb) {
                    Some(show_tmdb) => Title::Episode {
                        show_tmdb,
                        season,
                        episode,
                    },
                    None if e.show.trim().is_empty() => Title::Unknown,
                    None => Title::EpisodeNamed {
                        show: e.show.clone(),
                        season,
                        episode,
                    },
                }
            }
            Recognised::Unknown { .. } => Title::Unknown,
        }
    }
}

/// One search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query<'a> {
    pub title: &'a Title,
    /// The film's fingerprint ([`super::hash`]).
    pub hash: Option<&'a str>,
    /// The provider's codes ([`super::lang`]).
    pub languages: &'a [&'a str],
    pub forced: bool,
    /// From 1.
    pub page: u32,
}

/// Which of the API's hosts to use, and the login.
#[derive(Clone, PartialEq, Eq)]
pub struct Login {
    pub token: String,
    pub host: &'static str,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Login({})", self.host)
    }
}

const JSON: &str = "application/json";

fn request(key: &Key, login: Option<&Login>, target: String, body: Option<Value>) -> Request {
    Request {
        host: login.map_or(SUBTITLES_HOST, |l| l.host),
        target,
        bearer: login.map(|l| l.token.clone()),
        api_key: Some(key.0.clone()),
        accept: JSON,
        body: body.map(|b| b.to_text().into_bytes()),
    }
}

/// The search `q`; none when there is nothing to search by.
pub fn search(key: &Key, q: &Query<'_>) -> Option<Request> {
    let languages = q.languages.join(",");
    let page = q.page.to_string();
    let named = |t: &str| -> String {
        let t: String = t.trim().chars().take(MAX_TITLE).collect();
        t.to_lowercase()
    };
    let mut p: Vec<(&str, String)> = vec![
        (
            "foreign_parts_only",
            if q.forced { "only" } else { "exclude" }.to_string(),
        ),
        ("languages", languages),
    ];
    if let Some(h) = q.hash {
        p.push(("moviehash", h.to_string()));
    }
    let episode = |p: &mut Vec<(&str, String)>, season: u16, episode: u16| {
        p.push(("episode_number", episode.to_string()));
        p.push(("season_number", season.to_string()));
    };
    match q.title {
        Title::Film { tmdb } => p.push(("tmdb_id", tmdb.to_string())),
        Title::Episode {
            show_tmdb,
            season,
            episode: e,
        } => {
            p.push(("parent_tmdb_id", show_tmdb.to_string()));
            episode(&mut p, *season, *e);
        }
        Title::FilmNamed { title, year } => {
            p.push(("query", named(title)));
            p.push(("type", "movie".to_string()));
            if let Some(y) = year {
                p.push(("year", y.to_string()));
            }
        }
        Title::EpisodeNamed {
            show,
            season,
            episode: e,
        } => {
            p.push(("query", named(show)));
            p.push(("type", "episode".to_string()));
            episode(&mut p, *season, *e);
        }
        Title::Unknown => {
            // the files with this fingerprint, and nothing else
            q.hash?;
            p.push(("moviehash_match", "only".to_string()));
        }
    }
    if q.page > 1 {
        p.push(("page", page));
    }
    p.sort_by_key(|(k, _)| *k);
    let p: Vec<(&str, &str)> = p.iter().map(|(k, v)| (*k, v.as_str())).collect();
    Some(request(key, None, query("/api/v1/subtitles", &p), None))
}

/// A login with the user's account.
pub fn login(key: &Key, user: &str, password: &str) -> Request {
    let body = Value::Object(vec![
        ("username".into(), Value::String(user.into())),
        ("password".into(), Value::String(password.into())),
    ]);
    request(key, None, "/api/v1/login".into(), Some(body))
}

/// A link to the subtitle `file`, as SubRip.
pub fn download(key: &Key, login: Option<&Login>, file: u64) -> Request {
    let body = Value::Object(vec![
        ("file_id".into(), Value::Number(file as f64)),
        ("sub_format".into(), Value::String("srt".into())),
    ]);
    request(key, login, "/api/v1/download".into(), Some(body))
}

/// The request for a download's link; none when it leads anywhere but to the provider's own
/// hosts over HTTPS.
pub fn link_request(link: &str) -> Option<Request> {
    let (host, target) = known_url(link)?;
    (service(host) == Some(Service::OpenSubtitles)).then_some(Request {
        host,
        target,
        bearer: None,
        api_key: None,
        accept: "*/*",
        body: None,
    })
}

/// One subtitle the provider has.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// Its file, for [`download`].
    pub file: u64,
    /// The provider's language code, lower case.
    pub language: String,
    /// Made for this very file.
    pub hash_match: bool,
    /// The release it was made for (one or more), and its file's name.
    pub release: String,
    pub file_name: String,
    /// Frames a second; none when not said.
    pub fps: Option<f64>,
    pub forced: bool,
    pub hearing_impaired: bool,
    /// Translated by a program: `machine` (an old one), `ai` (a newer one).
    pub machine: bool,
    pub ai: bool,
    pub trusted: bool,
    pub downloads: u64,
    /// In how many files it comes.
    pub discs: u32,
    /// What it says it is for.
    pub tmdb: Option<u32>,
    pub show_tmdb: Option<u32>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
}

/// A page of a search's answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub entries: Vec<Entry>,
    /// How many pages there are.
    pub pages: u32,
}

/// Why there is no answer to go on with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The provider can't be reached, or not in time.
    Network,
    /// The key isn't taken.
    Key,
    /// The token, or the name and password, aren't taken; or there are none and this needs them.
    Login,
    /// No more downloads today; how long until there are, when the answer says.
    Limit { resets_in: Option<Duration> },
    /// Too many requests just now; how long to wait, when the answer says.
    Busy { wait: Option<Duration> },
    /// It fails for now (a 5xx).
    Down,
    /// The download's link is over.
    Gone,
    /// The file is larger than a subtitle is.
    TooLarge,
    /// An answer that makes no sense.
    Nonsense,
}

impl From<NetError> for Fault {
    fn from(e: NetError) -> Fault {
        match e {
            NetError::Connect(_) | NetError::Timeout | NetError::Io(_) => Fault::Network,
            NetError::TooLarge => Fault::TooLarge,
            NetError::BadResponse(_) | NetError::Redirect | NetError::Refused => Fault::Nonsense,
        }
    }
}

/// Which request an answer is to: a 401 means the key to one and the login to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    Search,
    Login,
    Download,
    Link,
}

/// The answer's fault, none for a success. `now`: seconds since the epoch, for a limit's end.
pub fn fault(asked: Asked, r: &Response, now: i64) -> Option<Fault> {
    let limit = || Fault::Limit {
        resets_in: resets_in(&r.body, now),
    };
    match (r.status, asked) {
        (200, _) => None,
        (401, Asked::Search) | (403, Asked::Search | Asked::Login | Asked::Download) => {
            Some(Fault::Key)
        }
        (401, Asked::Login | Asked::Download) => Some(Fault::Login),
        (406, Asked::Download) => Some(limit()),
        (410 | 404 | 403 | 401, Asked::Link) => Some(Fault::Gone),
        (429, _) => Some(Fault::Busy {
            wait: r.retry_after,
        }),
        (500..=599, _) => Some(Fault::Down),
        _ => Some(Fault::Nonsense),
    }
}

fn parse(body: &[u8]) -> Result<Value, Fault> {
    json::parse(body).map_err(|_| Fault::Nonsense)
}

fn text(v: Option<&Value>) -> String {
    v.and_then(Value::as_text)
        .map(|t| t.chars().take(MAX_TEXT).collect())
        .unwrap_or_default()
}

fn flag(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => *n == 1.0,
        Some(Value::Null | Value::String(_) | Value::Array(_) | Value::Object(_)) | None => false,
    }
}

/// The largest number a [`Value`] holds exactly: an id past it couldn't be asked for.
const MAX_ID: u64 = 1 << 53;

/// A whole number from 1 to [`MAX_ID`], from a number or a string of one.
fn id(v: Option<&Value>) -> Option<u64> {
    let v = v?;
    let n = match v.as_text() {
        Some(t) => t.parse().ok()?,
        None => u64::try_from(v.as_i64()?).ok()?,
    };
    (1..=MAX_ID).contains(&n).then_some(n)
}

fn small(v: Option<&Value>) -> Option<u32> {
    id(v).and_then(|n| u32::try_from(n).ok())
}

/// A search's answer. An entry without a file or a language is left out; the rest of a page is
/// read whatever one of them holds.
pub fn read_page(body: &[u8]) -> Result<Page, Fault> {
    let v = parse(body)?;
    let Some(data @ Value::Array(_)) = v.get("data") else {
        return Err(Fault::Nonsense);
    };
    let entries = data
        .items()
        .iter()
        .take(MAX_ENTRIES)
        .filter_map(|e| entry(e.get("attributes")?))
        .collect();
    Ok(Page {
        entries,
        pages: small(v.get("total_pages")).unwrap_or(1),
    })
}

fn entry(a: &Value) -> Option<Entry> {
    let files = a.get("files")?.items();
    let first = files.first()?;
    let about = a.get("feature_details");
    let about = |k: &str| about.and_then(|f| f.get(k));
    Some(Entry {
        file: id(first.get("file_id"))?,
        language: a.get("language")?.as_text()?.to_lowercase(),
        hash_match: flag(a.get("moviehash_match")),
        release: text(a.get("release")),
        file_name: text(first.get("file_name")),
        fps: a
            .get("fps")
            .and_then(Value::as_f64)
            .filter(|f| (10.0..=120.0).contains(f)),
        forced: flag(a.get("foreign_parts_only")),
        hearing_impaired: flag(a.get("hearing_impaired")),
        machine: flag(a.get("machine_translated")),
        ai: flag(a.get("ai_translated")),
        trusted: flag(a.get("from_trusted")),
        downloads: id(a.get("download_count")).unwrap_or(0),
        discs: small(a.get("nb_cd"))
            .unwrap_or(1)
            .max(u32::try_from(files.len()).unwrap_or(u32::MAX)),
        tmdb: small(about("tmdb_id")),
        show_tmdb: small(about("parent_tmdb_id")),
        season: about("season_number").and_then(Value::as_u32),
        episode: about("episode_number").and_then(Value::as_u32),
    })
}

/// A login's answer.
pub fn read_login(body: &[u8]) -> Result<Login, Fault> {
    let v = parse(body)?;
    let token = v
        .get("token")
        .and_then(Value::as_text)
        .filter(|t| t.len() <= MAX_TOKEN && t.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or(Fault::Nonsense)?;
    // a host name alone; only one of the two known ones is taken, the usual one for any other
    let host = match v.get("base_url").and_then(Value::as_text) {
        Some(h) if h.eq_ignore_ascii_case(SUBTITLES_VIP_HOST) => SUBTITLES_VIP_HOST,
        Some(_) | None => SUBTITLES_HOST,
    };
    Ok(Login {
        token: token.to_string(),
        host,
    })
}

/// A download's answer.
#[derive(Clone, PartialEq, Eq)]
pub struct Link {
    pub request: Request,
    /// How many more there are today, when it says.
    pub left: Option<u32>,
}

/// A download's answer read. One without a link that says none are left is the day's limit.
pub fn read_link(body: &[u8], now: i64) -> Result<Link, Fault> {
    let v = parse(body)?;
    let left = v.get("remaining").and_then(Value::as_i64);
    let Some(link) = v.get("link").and_then(Value::as_text) else {
        return Err(match left {
            Some(n) if n <= 0 => Fault::Limit {
                resets_in: resets_in(body, now),
            },
            Some(_) | None => Fault::Nonsense,
        });
    };
    Ok(Link {
        request: link_request(link).ok_or(Fault::Nonsense)?,
        left: left.map(|n| u32::try_from(n.max(0)).unwrap_or(u32::MAX)),
    })
}

/// The longest a limit lasts: a day, and an hour for a clock that is off.
const MAX_RESET: i64 = 25 * 3600;

/// How long until a day's downloads start again, as an answer says: `reset_time_utc` (a time),
/// else `reset_time` ("7 hours and 30 minutes").
fn resets_in(body: &[u8], now: i64) -> Option<Duration> {
    let v = parse(body).ok()?;
    let at = v
        .get("reset_time_utc")
        .and_then(Value::as_text)
        .and_then(utc_seconds)
        .map(|t| t - now);
    let left = at
        .filter(|s| (1..=MAX_RESET).contains(s))
        .or_else(|| spelled(v.get("reset_time")?.as_text()?))
        .filter(|s| (1..=MAX_RESET).contains(s))?;
    u64::try_from(left).ok().map(Duration::from_secs)
}

/// `2026-01-31T00:00:00.000Z` in seconds since the epoch.
fn utc_seconds(t: &str) -> Option<i64> {
    let t = t.get(..19).filter(|t| t.is_ascii())?;
    let b = t.as_bytes();
    let shaped = b[4] == b'-'
        && b[7] == b'-'
        && matches!(b[10], b'T' | b' ')
        && b[13] == b':'
        && b[16] == b':';
    if !shaped {
        return None;
    }
    let n = |from: usize, to: usize| -> Option<i64> {
        let d = &t[from..to];
        d.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| d.parse().ok())?
    };
    let (y, m, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let (hour, min, sec) = (n(11, 13)?, n(14, 16)?, n(17, 19)?);
    if !(1970..=9999).contains(&y)
        || !(1..=12).contains(&m)
        || !(1..=31).contains(&d)
        || hour > 23
        || min > 59
        || sec > 60
    {
        return None;
    }
    // days since the epoch, counted in years that start in March
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + d - 1 - 719_468;
    Some(days * 86_400 + hour * 3600 + min * 60 + sec)
}

/// `23 hours and 57 minutes` in seconds.
fn spelled(t: &str) -> Option<i64> {
    let mut total = 0i64;
    let mut number = None;
    for w in t.split_whitespace().take(12) {
        if let Ok(n) = w.parse::<u16>() {
            number = Some(i64::from(n));
            continue;
        }
        let unit = match w.trim_end_matches([',', '.']).trim_end_matches('s') {
            "hour" => 3600,
            "minute" => 60,
            "second" => 1,
            _ => continue,
        };
        total += number.take()? * unit;
    }
    (total > 0).then_some(total)
}

#[cfg(test)]
mod tests;
