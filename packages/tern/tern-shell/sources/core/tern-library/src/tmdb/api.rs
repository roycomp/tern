// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! TMDB's API v3 (docs/logs/2026-12-15-library-research.md, section A): the requests the
//! library makes, and their answers read into the store's records.
//!
//! - **The key** ([`Key::parse`]) by its shape: 32 hexadecimal digits are a v3 API key, sent
//!   as the `api_key` parameter; anything else is taken as a v4 read access token, sent as
//!   `Authorization: Bearer`.
//! - **Requests** carry only what was parsed from a name (a title or a show's name, a year),
//!   an id, the language and the adult switch: never a path or a file's name.
//! - **A film's details** in one request: `append_to_response=release_dates,credits,images,
//!   external_ids` and `include_image_language=<lang>,en,null`. A show's with
//!   `content_ratings,credits,images,external_ids`; a season's on its own.
//! - **Pictures** chosen from `images` ([`Words`]): a poster or a logo in the library's
//!   language first, then English, then those without text (`null`); a backdrop without text
//!   first (TMDB tags a backdrop with a language when the title is drawn on it), then the
//!   language's, then English; the best voted within each; the details' own path when the
//!   list has none. Fetched at [`POSTER`], the backdrop size the settings say
//!   ([`backdrop`], in [`Context::backdrop`]), [`LOGO`], [`STILL`]; the cast's portraits at
//!   [`PROFILE`], only once a UI asks for one.
//! - **People:** the top [`CAST`] of the cast in billing order with their portraits; a
//!   film's directors and writers ([`WRITER_JOBS`]); a show's creators (`created_by`); at
//!   most [`CREW`] of each.
//! - **The certification** is the one for the language's country (`en-US`: US; `fr`: FR),
//!   else the US one: a film's theatrical release first, then the others; a show's content
//!   rating.

use crate::store::films::CollectionDetails;
use crate::store::meta::{
    CastRecord, CollectionRecord, EpisodeRecord, PersonRecord, PictureRef, SeasonRecord, TitleKind,
    TitleRecord,
};
use tern_core::json::{self, Value};
use tern_core::prefs::BackdropSize;

use super::http::{API_HOST, IMAGE_HOST, Request, query};

/// The sizes pictures are fetched at (docs/logs/2026-12-15-library-research.md, F).
pub const POSTER: &str = "w342";
/// A backdrop to choose from, shown small.
pub const BACKDROP_PREVIEW: &str = "w780";
pub const LOGO: &str = "w500";
pub const STILL: &str = "w300";
/// A cast member's portrait (TMDB's profile sizes: w45, w185, h632, original).
pub const PROFILE: &str = "w185";
/// Backdrops 1280 wide (720p): one of TMDB's documented sizes.
pub const BACKDROP_720: &str = "w1280";
/// Backdrops 1920 wide (1080p): a size TMDB's image server answers but doesn't document
/// (docs/logs/2026-12-17-ratings-discover-research.md, A2): exactly 1920 wide, upscaled from
/// a smaller upload.
pub const BACKDROP_1080: &str = "w1920";
/// Backdrops 3840 by 2160 (4K): undocumented too, an exact box (cropped to fill it, upscaled
/// from a smaller upload).
pub const BACKDROP_4K: &str = "w3840_and_h2160_bestv2";
/// The file as it was uploaded (a backdrop: 1280 to 3840 wide).
pub const ORIGINAL: &str = "original";
/// Every size a picture is asked at: nothing else is sent.
pub const SIZES: [&str; 9] = [
    POSTER,
    BACKDROP_PREVIEW,
    LOGO,
    STILL,
    PROFILE,
    BACKDROP_720,
    BACKDROP_1080,
    BACKDROP_4K,
    ORIGINAL,
];

/// The size backdrops are fetched at, for the setting.
pub fn backdrop(size: BackdropSize) -> &'static str {
    match size {
        BackdropSize::P720 => BACKDROP_720,
        BackdropSize::P1080 => BACKDROP_1080,
        BackdropSize::Uhd => BACKDROP_4K,
        BackdropSize::Original => ORIGINAL,
    }
}

/// Whether TMDB's image server may refuse `size` (`400`, "Image size not supported") where
/// it has the picture: the sizes it doesn't document. Such a picture is fetched at
/// [`ORIGINAL`] instead.
pub fn may_refuse(size: &str) -> bool {
    size == BACKDROP_1080 || size == BACKDROP_4K
}
/// The cast kept, in billing order.
pub const CAST: usize = 20;
/// The directors, or the writers, kept.
pub const CREW: usize = 10;
/// The crew's jobs that make a film's writers (TMDB's "Writing" department has more: story,
/// novel, characters; those are left out).
pub const WRITER_JOBS: [&str; 2] = ["Screenplay", "Writer"];

/// A TMDB key, by its shape.
#[derive(Clone, PartialEq, Eq)]
pub enum Key {
    /// v3: the `api_key` parameter.
    ApiKey(String),
    /// v4: `Authorization: Bearer`.
    Bearer(String),
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Key::ApiKey(_) => f.write_str("ApiKey(…)"),
            Key::Bearer(_) => f.write_str("Bearer(…)"),
        }
    }
}

impl Key {
    /// The key's form by its shape; none for an empty one.
    pub fn parse(key: &str) -> Option<Key> {
        let key = key.trim();
        if key.is_empty() {
            return None;
        }
        if key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit()) {
            Some(Key::ApiKey(key.to_string()))
        } else {
            Some(Key::Bearer(key.to_string()))
        }
    }
}

/// A request that only checks a key: TMDB's configuration (`/3/configuration`), answered
/// 200 for a key it takes and 401 for one it doesn't (the setup page's check,
/// docs/decisions/0017-phone-setup-first-boot-and-ssh.md).
pub fn key_check(key: &Key) -> Request {
    let (target, bearer) = match key {
        Key::ApiKey(k) => (query("/3/configuration", &[("api_key", k)]), None),
        Key::Bearer(t) => ("/3/configuration".to_string(), Some(t.clone())),
    };
    Request {
        host: API_HOST,
        target,
        bearer,
        api_key: None,
        accept: "application/json",
        body: None,
    }
}

/// What every request of the library carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Context {
    pub key: Key,
    /// `en-US`, `fr`.
    pub language: String,
    pub adult: bool,
    /// The size backdrops are fetched at.
    pub backdrop: BackdropSize,
    /// The country Explore's lists are of (two upper-case letters: `explore.region`, or the
    /// one `tern-host` worked out: `crate::explore::auto_region`).
    pub region: String,
    /// Explore's lists hold only titles first made in English (`explore.english_only`).
    pub english_only: bool,
}

/// What a `discover` call asks besides where the titles are available
/// ([`Context::discover`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Discover<'a> {
    /// The most popular first.
    Popular,
    /// Those released (a show: first aired) from `from` (none: ever) to `to` (`YYYY-MM-DD`)
    /// with at least `votes` votes, the best voted first. Of films, the genres TMDB's own
    /// "top rated" leaves out are left out too (99, documentaries; 10755); of shows, none
    /// (as TMDB's own "top rated" shows), nor shows with no first air date.
    Top {
        from: Option<&'a str>,
        to: &'a str,
        votes: u32,
    },
}

impl Context {
    /// What Explore's lists fetched now are kept for ([`crate::explore::scope`]).
    pub fn explore_scope(&self) -> String {
        crate::explore::scope(&self.language, &self.region, self.english_only)
    }

    /// The image server's size for backdrops ([`backdrop`]).
    pub fn backdrop_size(&self) -> &'static str {
        backdrop(self.backdrop)
    }

    /// The language's own part (`en` of `en-US`), as `include_image_language` takes it.
    pub fn image_language(&self) -> String {
        self.language
            .split('-')
            .next()
            .unwrap_or("en")
            .to_ascii_lowercase()
    }

    /// The language's country (`US` of `en-US`), for certifications; none without one.
    pub fn country(&self) -> Option<String> {
        self.language
            .split_once('-')
            .map(|(_, c)| c.to_ascii_uppercase())
    }

    /// `include_image_language`: the language, English, none, without repeats.
    fn image_languages(&self) -> String {
        let lang = self.image_language();
        if lang == "en" {
            "en,null".into()
        } else {
            format!("{lang},en,null")
        }
    }

    /// A request to the API for `path` with `params` (the key added as its form says).
    fn api(&self, path: &str, params: &[(&str, &str)]) -> Request {
        let mut all: Vec<(&str, &str)> = params.to_vec();
        let bearer = match &self.key {
            Key::ApiKey(k) => {
                all.push(("api_key", k));
                None
            }
            Key::Bearer(t) => Some(t.clone()),
        };
        Request {
            host: API_HOST,
            target: query(path, &all),
            bearer,
            api_key: None,
            accept: "application/json",
            body: None,
        }
    }

    fn adult(&self) -> &'static str {
        if self.adult { "true" } else { "false" }
    }

    /// A film's search by its title, the year if known: `primary_release_year` when
    /// `strict`, else no year at all (the matcher weighs the years).
    pub fn search_movie(&self, title: &str, year: Option<u16>, strict: bool) -> Request {
        let y = year.map(|y| y.to_string());
        let mut p = vec![
            ("query", title),
            ("include_adult", self.adult()),
            ("language", self.language.as_str()),
            ("page", "1"),
        ];
        if strict && let Some(y) = y.as_deref() {
            p.push(("primary_release_year", y));
        }
        self.api("/3/search/movie", &p)
    }

    /// A show's search by its name, its first year if known (`first_air_date_year` when
    /// `strict`).
    pub fn search_tv(&self, name: &str, year: Option<u16>, strict: bool) -> Request {
        let y = year.map(|y| y.to_string());
        let mut p = vec![
            ("query", name),
            ("include_adult", self.adult()),
            ("language", self.language.as_str()),
            ("page", "1"),
        ];
        if strict && let Some(y) = y.as_deref() {
            p.push(("first_air_date_year", y));
        }
        self.api("/3/search/tv", &p)
    }

    /// Films and shows (and people, which the reader leaves out) by what the user typed, its
    /// first page in TMDB's order (`/3/search/multi`): the text sent as it is, with the
    /// language and the adult switch (the library's search; `crate::search`).
    pub fn search_multi(&self, text: &str) -> Request {
        self.api(
            "/3/search/multi",
            &[
                ("query", text),
                ("include_adult", self.adult()),
                ("language", self.language.as_str()),
                ("page", "1"),
            ],
        )
    }

    /// A title by its IMDb id (`tt` and digits).
    pub fn find_imdb(&self, imdb: &str) -> Request {
        let id: String = imdb.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        self.api(
            &format!("/3/find/{id}"),
            &[
                ("external_source", "imdb_id"),
                ("language", self.language.as_str()),
            ],
        )
    }

    /// What TMDB has under a TVDB id (a show Sonarr names by it alone).
    pub fn find_tvdb(&self, tvdb: u32) -> Request {
        self.api(
            &format!("/3/find/{tvdb}"),
            &[
                ("external_source", "tvdb_id"),
                ("language", self.language.as_str()),
            ],
        )
    }

    /// A film's details, with its certifications, credits, pictures and ids.
    pub fn movie(&self, id: i64) -> Request {
        let images = self.image_languages();
        self.api(
            &format!("/3/movie/{id}"),
            &[
                ("language", self.language.as_str()),
                (
                    "append_to_response",
                    "release_dates,credits,images,external_ids",
                ),
                ("include_image_language", images.as_str()),
            ],
        )
    }

    /// A show's details, with its ratings, credits, pictures and ids.
    pub fn tv(&self, id: i64) -> Request {
        let images = self.image_languages();
        self.api(
            &format!("/3/tv/{id}"),
            &[
                ("language", self.language.as_str()),
                (
                    "append_to_response",
                    "content_ratings,credits,images,external_ids",
                ),
                ("include_image_language", images.as_str()),
            ],
        )
    }

    /// A show's ids elsewhere (`/3/tv/<id>/external_ids`): its TVDB id, for Sonarr
    /// ([`read_tvdb_id`]).
    pub fn tv_external_ids(&self, id: u64) -> Request {
        self.api(&format!("/3/tv/{id}/external_ids"), &[])
    }

    /// Every poster and backdrop of a film or a show (in the library's language, English
    /// and without words): asked only when the user chooses artwork.
    pub fn images(&self, kind: TitleKind, id: i64) -> Request {
        let images = self.image_languages();
        self.api(
            &format!("/3/{}/{id}/images", tmdb_path(kind)),
            &[("include_image_language", images.as_str())],
        )
    }

    /// A page (from 1) of TMDB's films or shows of `kind` available in the context's country
    /// by `source` ([`crate::explore::Source`]: on a service or to rent or buy as a
    /// download; or, films only, released there on disc or as a download from
    /// [`crate::explore::RELEASED_DAYS`] before `now`'s day to that day), as `what` asks
    /// (Explore). With `english_only`, only titles first made in English. The parameters
    /// in a fixed order: the language, the order, the list's own, the source's, the
    /// language's filter, the page.
    pub fn discover(
        &self,
        kind: TitleKind,
        source: crate::explore::Source,
        what: Discover<'_>,
        now: i64,
        page: u8,
    ) -> Request {
        use crate::explore::{
            ENGLISH, MONETIZATION, RELEASE_TYPES, RELEASED_DAYS, Source, iso_day,
        };
        let page = page.to_string();
        let today = iso_day(now);
        let since = iso_day(now - RELEASED_DAYS * 86_400);
        let votes = match what {
            Discover::Top { votes, .. } => votes.to_string(),
            Discover::Popular => String::new(),
        };
        let mut p = vec![("language", self.language.as_str())];
        match what {
            Discover::Popular => p.push(("sort_by", "popularity.desc")),
            Discover::Top { .. } => {
                p.push(("sort_by", "vote_average.desc"));
                p.push(("vote_count.gte", votes.as_str()));
            }
        }
        let (gte, lte) = match kind {
            TitleKind::Film => {
                if matches!(what, Discover::Top { .. }) {
                    p.push(("without_genres", "99,10755"));
                }
                p.extend([("include_adult", self.adult()), ("include_video", "false")]);
                ("primary_release_date.gte", "primary_release_date.lte")
            }
            TitleKind::Show => {
                p.extend([
                    ("include_adult", self.adult()),
                    ("include_null_first_air_dates", "false"),
                ]);
                ("first_air_date.gte", "first_air_date.lte")
            }
        };
        if let Discover::Top { from, to, .. } = what {
            p.push((lte, to));
            if let Some(f) = from {
                p.push((gte, f));
            }
        }
        match source {
            Source::Watch => p.extend([
                ("watch_region", self.region.as_str()),
                ("with_watch_monetization_types", MONETIZATION),
            ]),
            Source::Release => p.extend([
                ("region", self.region.as_str()),
                ("with_release_type", RELEASE_TYPES),
                ("release_date.gte", since.as_str()),
                ("release_date.lte", today.as_str()),
            ]),
        }
        if self.english_only {
            p.push(("with_original_language", ENGLISH));
        }
        p.push(("page", page.as_str()));
        self.api(&format!("/3/discover/{}", tmdb_path(kind)), &p)
    }

    /// A film's or a show's details alone (title, overview, pictures' paths), for an Explore
    /// list's title.
    pub fn brief(&self, kind: TitleKind, id: i64) -> Request {
        self.api(
            &format!("/3/{}/{id}", tmdb_path(kind)),
            &[("language", self.language.as_str())],
        )
    }

    /// A collection's details: its name, overview and films (`parts`), ADR-0018.
    pub fn collection(&self, id: i64) -> Request {
        self.api(
            &format!("/3/collection/{id}"),
            &[("language", self.language.as_str())],
        )
    }

    /// A collection's posters and backdrops (and logos, when TMDB gives them), in the
    /// library's language, English and without words, to choose its pictures as a title's.
    pub fn collection_images(&self, id: i64) -> Request {
        let images = self.image_languages();
        self.api(
            &format!("/3/collection/{id}/images"),
            &[("include_image_language", images.as_str())],
        )
    }

    /// A show's season with its episodes.
    pub fn season(&self, id: i64, number: u16) -> Request {
        self.api(
            &format!("/3/tv/{id}/season/{number}"),
            &[("language", self.language.as_str())],
        )
    }
}

/// TMDB's name of a kind in its paths: `movie`, `tv`.
fn tmdb_path(kind: TitleKind) -> &'static str {
    match kind {
        TitleKind::Film => "movie",
        TitleKind::Show => "tv",
    }
}

/// A picture's request: `path` (TMDB's, `/abc.jpg`) at `size`, one of the sizes the
/// library uses (none for any other). A logo TMDB has as a drawing (`.svg`, sent as it is at
/// any size) is asked as the `.png` the image server makes of it, at the size.
pub fn picture(size: &str, path: &str) -> Option<Request> {
    let file = path.strip_prefix('/')?;
    let ok = !file.is_empty()
        && !file.starts_with('.')
        && file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    if !ok || !SIZES.contains(&size) {
        return None;
    }
    let target = match file.strip_suffix(".svg") {
        Some(name) => format!("/t/p/{size}/{name}.png"),
        None => format!("/t/p/{size}/{file}"),
    };
    Some(Request {
        host: IMAGE_HOST,
        target,
        bearer: None,
        api_key: None,
        accept: "image/webp,image/png,image/jpeg",
        body: None,
    })
}

/// Why an answer can't be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadError {
    Json(json::Error),
    /// JSON, but not what was asked (no `id`, no `results`).
    Shape(&'static str),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::Json(e) => write!(f, "{e}"),
            ReadError::Shape(what) => write!(f, "not TMDB's answer: {what}"),
        }
    }
}

fn parse(body: &[u8]) -> Result<Value, ReadError> {
    json::parse(body).map_err(ReadError::Json)
}

/// One of a search's results.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub id: i64,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<u16>,
    pub popularity: f64,
}

/// The year of `YYYY-MM-DD`.
pub fn year_of(date: Option<&str>) -> Option<u16> {
    let d = date?;
    let y = d.get(..4)?;
    if !y.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    y.parse().ok().filter(|y| (1800..=2200).contains(y))
}

/// A date as TMDB gives it, kept when it is `YYYY-MM-DD`.
fn date(v: Option<&Value>) -> Option<String> {
    let d = v?.as_text()?;
    let ok = d.len() == 10
        && d.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    ok.then(|| d.to_string())
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key)?.as_text().map(str::to_string)
}

/// A search's results (`kind` says which names to read: `title` or `name`).
pub fn read_search(kind: TitleKind, body: &[u8]) -> Result<Vec<Found>, ReadError> {
    let v = parse(body)?;
    let results = v
        .get("results")
        .ok_or(ReadError::Shape("no results"))?
        .items();
    Ok(results.iter().filter_map(|r| found(kind, r)).collect())
}

fn found(kind: TitleKind, r: &Value) -> Option<Found> {
    let (title, original, date_key) = match kind {
        TitleKind::Film => ("title", "original_title", "release_date"),
        TitleKind::Show => ("name", "original_name", "first_air_date"),
    };
    Some(Found {
        id: r.get("id")?.as_i64().filter(|&id| id > 0)?,
        title: text(r, title)?,
        original_title: text(r, original),
        year: year_of(date(r.get(date_key)).as_deref()),
        popularity: r.get("popularity").and_then(Value::as_f64).unwrap_or(0.0),
    })
}

/// `/find`'s answer: the first film or show of `kind`.
pub fn read_find(kind: TitleKind, body: &[u8]) -> Result<Option<Found>, ReadError> {
    let v = parse(body)?;
    let list = match kind {
        TitleKind::Film => "movie_results",
        TitleKind::Show => "tv_results",
    };
    Ok(v.get(list)
        .map(Value::items)
        .unwrap_or_default()
        .iter()
        .find_map(|r| found(kind, r)))
}

/// Which pictures of a list come first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Words {
    /// A poster's or a logo's: in the library's language, then English, then without text.
    Language,
    /// A backdrop's: without text (`iso_639_1` null: TMDB tags the ones with the title drawn
    /// on them with its language), then the library's language, then English.
    Without,
}

/// The pictures of `list` (`images.posters` …) the order `words` says allows, the best first
/// (by rank; in each the best voted, then the most votes).
fn ranked(list: Option<&Value>, ctx: &Context, size: &'static str, words: Words) -> Vec<String> {
    let lang = ctx.image_language();
    let rank = |v: &Value| -> Option<u8> {
        let (language, english, none) = match words {
            Words::Language => (0, 1, 2),
            Words::Without => (1, 2, 0),
        };
        match v.get("iso_639_1") {
            Some(Value::String(l)) if l.eq_ignore_ascii_case(&lang) => Some(language),
            Some(Value::String(l)) if l.eq_ignore_ascii_case("en") => Some(english),
            None | Some(Value::Null) => Some(none),
            Some(_) => None,
        }
    };
    let mut all: Vec<(u8, f64, f64, String)> = list
        .map(Value::items)
        .unwrap_or_default()
        .iter()
        .filter_map(|p| {
            let path = p.get("file_path")?.as_text()?.to_string();
            picture(size, &path)?;
            let votes = p.get("vote_average").and_then(Value::as_f64).unwrap_or(0.0);
            let count = p.get("vote_count").and_then(Value::as_f64).unwrap_or(0.0);
            Some((rank(p)?, votes, count, path))
        })
        .collect();
    // stable: equals stay in TMDB's order (as the first of them was the one chosen)
    all.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(b.1.total_cmp(&a.1))
            .then(b.2.total_cmp(&a.2))
    });
    all.into_iter().map(|(_, _, _, path)| path).collect()
}

/// A list's films or shows (`/3/movie/popular`, `/3/discover/tv` …: `results`), each with its
/// title, year, overview and pictures (at [`POSTER`] and the backdrop size in use), in its
/// order.
pub fn read_list(
    kind: TitleKind,
    body: &[u8],
    ctx: &Context,
) -> Result<Vec<crate::store::ratings::ExploreRecord>, ReadError> {
    let v = parse(body)?;
    let results = v
        .get("results")
        .ok_or(ReadError::Shape("no results"))?
        .items();
    Ok(results
        .iter()
        .filter_map(|r| list_title(kind, r, ctx))
        .collect())
}

/// A `discover` page's films or shows ([`read_list`]) with their popularity and TMDB's
/// vote, for merging the sources of a list (`crate::explore::merge`).
pub fn read_discover(
    kind: TitleKind,
    body: &[u8],
    ctx: &Context,
) -> Result<Vec<crate::explore::Found>, ReadError> {
    let v = parse(body)?;
    let results = v
        .get("results")
        .ok_or(ReadError::Shape("no results"))?
        .items();
    let number = |r: &Value, key: &str| {
        r.get(key)
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite())
            .unwrap_or(0.0)
    };
    Ok(results
        .iter()
        .filter_map(|r| {
            Some(crate::explore::Found {
                title: list_title(kind, r, ctx)?,
                popularity: number(r, "popularity"),
                vote: number(r, "vote_average"),
            })
        })
        .collect())
}

/// A film or a show of a list, or one's details alone (`/3/movie/{id}`, `/3/tv/{id}`): a
/// film's title and release date, a show's name and first air date.
fn list_title(
    kind: TitleKind,
    r: &Value,
    ctx: &Context,
) -> Option<crate::store::ratings::ExploreRecord> {
    let pic = |key: &str, size: &'static str| {
        text(r, key)
            .filter(|p| picture(size, p).is_some())
            .map(|path| PictureRef { path, size })
    };
    let (title, date_key) = match kind {
        TitleKind::Film => ("title", "release_date"),
        TitleKind::Show => ("name", "first_air_date"),
    };
    Some(crate::store::ratings::ExploreRecord {
        tmdb: r.get("id")?.as_i64().filter(|&id| id > 0)?,
        title: text(r, title)?,
        year: year_of(date(r.get(date_key)).as_deref()),
        overview: text(r, "overview"),
        poster: pic("poster_path", POSTER),
        // TMDB's own pick, which may have the title drawn on it: a list names no other (one
        // without text would take a request for each title's images)
        backdrop: pic("backdrop_path", ctx.backdrop_size()),
    })
}

/// A film or a show TMDB's search found ([`read_search_multi`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchRecord {
    pub kind: TitleKind,
    /// Its TMDB id, title, year, overview and pictures, as an Explore list's title.
    pub title: crate::store::ratings::ExploreRecord,
    /// Its title in its own language, when it differs.
    pub original_title: Option<String>,
    /// TMDB's users' mean vote on a scale of 100 (7.4 is 74) and how many voted; none when
    /// nobody has.
    pub vote: Option<(u8, u32)>,
    /// The language it was first made in (ISO 639-1, `en`), as TMDB says; none when it
    /// doesn't. For the order only ([`read_search_multi`]).
    pub original_language: Option<String>,
}

/// `/3/search/multi`'s films and shows, the people and anything else left out: every one,
/// those first made in English first (the user asked so: search ranks English titles
/// higher, and filters nothing), each part in TMDB's order ([`english_first`]).
pub fn read_search_multi(body: &[u8], ctx: &Context) -> Result<Vec<SearchRecord>, ReadError> {
    let v = parse(body)?;
    let results = v
        .get("results")
        .ok_or(ReadError::Shape("no results"))?
        .items();
    let mut found: Vec<SearchRecord> = results
        .iter()
        .filter_map(|r| {
            let (kind, original) = match r.get("media_type")?.as_text()? {
                "movie" => (TitleKind::Film, "original_title"),
                "tv" => (TitleKind::Show, "original_name"),
                _ => return None,
            };
            let title = list_title(kind, r, ctx)?;
            let original_title = text(r, original).filter(|o| *o != title.title);
            let count = r.get("vote_count").and_then(Value::as_f64).unwrap_or(0.0);
            let mean = r.get("vote_average").and_then(Value::as_f64).unwrap_or(0.0);
            let vote = (count >= 1.0 && mean.is_finite()).then(|| {
                // tenths of TMDB's 0 to 10, held within the scale; the count as TMDB says
                let value = (mean * 10.0).round().clamp(0.0, 100.0) as u8;
                (value, count.min(f64::from(u32::MAX)) as u32)
            });
            Some(SearchRecord {
                kind,
                title,
                original_title,
                vote,
                original_language: text(r, "original_language").map(|l| l.to_ascii_lowercase()),
            })
        })
        .collect();
    english_first(&mut found);
    Ok(found)
}

/// Search's titles first made in English before the others, each part in the order it had
/// (TMDB's, by its relevance and popularity).
pub fn english_first(found: &mut [SearchRecord]) {
    found.sort_by_key(|r| r.original_language.as_deref() != Some(crate::explore::ENGLISH));
}

/// One film's or show's details alone ([`Context::brief`]) as an Explore list's title.
pub fn read_brief(
    kind: TitleKind,
    body: &[u8],
    ctx: &Context,
) -> Result<crate::store::ratings::ExploreRecord, ReadError> {
    let v = parse(body)?;
    list_title(kind, &v, ctx).ok_or(ReadError::Shape("no title"))
}

/// The most posters, and the most backdrops, [`read_images`] gives.
pub const CHOICES: usize = 40;

/// A title's posters and backdrops to choose from (`/3/movie/{id}/images`, `/3/tv/…`), the
/// best first (the backdrops without text first: [`Words`]), at most [`CHOICES`] of each,
/// each path once.
pub fn read_images(
    body: &[u8],
    ctx: &Context,
) -> Result<(Vec<PictureRef>, Vec<PictureRef>), ReadError> {
    let v = parse(body)?;
    if v.get("posters").is_none() && v.get("backdrops").is_none() {
        return Err(ReadError::Shape("no pictures"));
    }
    let list = |key: &str, size: &'static str, words: Words| {
        let mut out: Vec<PictureRef> = Vec::new();
        for path in ranked(v.get(key), ctx, size, words) {
            if out.len() < CHOICES && !out.iter().any(|p| p.path == path) {
                out.push(PictureRef { path, size });
            }
        }
        out
    };
    Ok((
        list("posters", POSTER, Words::Language),
        list("backdrops", ctx.backdrop_size(), Words::Without),
    ))
}

/// The best picture of `list` (`images.posters` …) in the order `words` says, else the
/// details' own `fallback` path.
fn choose(
    list: Option<&Value>,
    ctx: &Context,
    size: &'static str,
    words: Words,
    fallback: Option<String>,
) -> Option<PictureRef> {
    let best = ranked(list, ctx, size, words).into_iter().next();
    best.or(fallback)
        .filter(|p| picture(size, p).is_some())
        .map(|path| PictureRef { path, size })
}

/// The cast (billing order, each with their portrait), and of the crew those of the jobs
/// `directing` and those of the jobs `writing`, each once, in TMDB's order, at most [`CREW`].
fn people(credits: Option<&Value>, directing: &[&str], writing: &[&str]) -> People {
    let Some(c) = credits else {
        return People::default();
    };
    type Billed = (i64, i64, String, Option<String>, Option<PictureRef>);
    let mut cast: Vec<Billed> = c
        .get("cast")
        .map(Value::items)
        .unwrap_or_default()
        .iter()
        .filter_map(|p| {
            Some((
                p.get("order").and_then(Value::as_i64).unwrap_or(i64::MAX),
                p.get("id")?.as_i64()?,
                text(p, "name")?,
                text(p, "character"),
                text(p, "profile_path")
                    .filter(|path| picture(PROFILE, path).is_some())
                    .map(|path| PictureRef {
                        path,
                        size: PROFILE,
                    }),
            ))
        })
        .collect();
    cast.sort_by_key(|(order, ..)| *order);
    let mut seen = Vec::new();
    let cast = cast
        .into_iter()
        .filter(|(_, id, ..)| {
            let new = !seen.contains(id);
            seen.push(*id);
            new
        })
        .take(CAST)
        .map(|(_, id, name, character, profile)| (id, name, character, profile))
        .collect();
    let crew = c.get("crew").map(Value::items).unwrap_or_default();
    let of = |jobs: &[&str]| {
        let mut out: Vec<PersonRecord> = Vec::new();
        for p in crew.iter() {
            if p.get("job")
                .and_then(Value::as_str)
                .is_some_and(|j| jobs.contains(&j))
                && let (Some(id), Some(name)) =
                    (p.get("id").and_then(Value::as_i64), text(p, "name"))
                && !out.iter().any(|(d, _)| *d == id)
                && out.len() < CREW
            {
                out.push((id, name));
            }
        }
        out
    };
    People {
        cast,
        directors: of(directing),
        writers: of(writing),
    }
}

/// A title's people as [`people`] reads them.
#[derive(Default)]
struct People {
    cast: Vec<CastRecord>,
    directors: Vec<PersonRecord>,
    writers: Vec<PersonRecord>,
}

fn genres(v: &Value) -> Vec<String> {
    v.get("genres")
        .map(Value::items)
        .unwrap_or_default()
        .iter()
        .filter_map(|g| text(g, "name"))
        .collect()
}

/// A film's certification for the context's country (else the US): the theatrical
/// release's (type 3), else the first one given.
fn film_certification(v: &Value, ctx: &Context) -> Option<String> {
    let countries = v.get("release_dates")?.get("results")?.items();
    let pick = |country: &str| {
        let c = countries.iter().find(|c| {
            c.get("iso_3166_1")
                .and_then(Value::as_str)
                .is_some_and(|x| x.eq_ignore_ascii_case(country))
        })?;
        let dates = c.get("release_dates")?.items();
        fn cert(d: &Value) -> Option<&str> {
            d.get("certification").and_then(Value::as_text)
        }
        dates
            .iter()
            .find(|d| d.get("type").and_then(Value::as_i64) == Some(3) && cert(d).is_some())
            .or_else(|| dates.iter().find(|d| cert(d).is_some()))
            .and_then(cert)
            .map(str::to_string)
    };
    ctx.country().and_then(|c| pick(&c)).or_else(|| pick("US"))
}

/// A show's content rating for the context's country (else the US).
fn show_rating(v: &Value, ctx: &Context) -> Option<String> {
    let list = v.get("content_ratings")?.get("results")?.items();
    let pick = |country: &str| {
        list.iter()
            .find(|c| {
                c.get("iso_3166_1")
                    .and_then(Value::as_str)
                    .is_some_and(|x| x.eq_ignore_ascii_case(country))
            })
            .and_then(|c| c.get("rating")?.as_text().map(str::to_string))
    };
    ctx.country().and_then(|c| pick(&c)).or_else(|| pick("US"))
}

fn imdb(v: &Value) -> Option<String> {
    let id = v
        .get("imdb_id")
        .or_else(|| v.get("external_ids")?.get("imdb_id"))?
        .as_text()?;
    (id.starts_with("tt") && id.len() <= 16 && id[2..].bytes().all(|b| b.is_ascii_digit()))
        .then(|| id.to_string())
}

/// A film's details (`/3/movie/{id}` with what is appended).
pub fn read_movie(body: &[u8], ctx: &Context) -> Result<TitleRecord, ReadError> {
    let v = parse(body)?;
    let tmdb = v
        .get("id")
        .and_then(Value::as_i64)
        .ok_or(ReadError::Shape("no id"))?;
    let title = text(&v, "title").ok_or(ReadError::Shape("no title"))?;
    let images = v.get("images");
    let release = date(v.get("release_date"));
    let People {
        cast,
        directors,
        writers,
    } = people(v.get("credits"), &["Director"], &WRITER_JOBS);
    Ok(TitleRecord {
        tmdb,
        imdb: imdb(&v),
        original_title: text(&v, "original_title").filter(|o| *o != title),
        title,
        year: year_of(release.as_deref()),
        date: release,
        overview: text(&v, "overview"),
        runtime: v.get("runtime").and_then(Value::as_u32).filter(|&r| r > 0),
        genres: genres(&v),
        certification: film_certification(&v, ctx),
        poster: choose(
            images.and_then(|i| i.get("posters")),
            ctx,
            POSTER,
            Words::Language,
            text(&v, "poster_path"),
        ),
        backdrop: choose(
            images.and_then(|i| i.get("backdrops")),
            ctx,
            ctx.backdrop_size(),
            Words::Without,
            text(&v, "backdrop_path"),
        ),
        logo: choose(
            images.and_then(|i| i.get("logos")),
            ctx,
            LOGO,
            Words::Language,
            None,
        ),
        cast,
        directors,
        writers,
        collection: belongs_to(&v, ctx),
    })
}

/// The collection a film's details name (`belongs_to_collection`: an id, a name, its
/// poster's and backdrop's paths); none when it is `null` or without an id or a name.
fn belongs_to(v: &Value, ctx: &Context) -> Option<CollectionRecord> {
    let c = v.get("belongs_to_collection")?;
    let path = |key: &str, size: &'static str| {
        text(c, key)
            .filter(|p| picture(size, p).is_some())
            .map(|path| PictureRef { path, size })
    };
    Some(CollectionRecord {
        tmdb: c.get("id")?.as_i64().filter(|&id| id > 0)?,
        name: text(c, "name")?,
        poster: path("poster_path", POSTER),
        backdrop: path("backdrop_path", ctx.backdrop_size()),
    })
}

/// A collection's details (`/3/collection/{id}`), its pictures chosen from its images'
/// answer when there is one (`/3/collection/{id}/images`: posters and logos in the library's
/// language first, backdrops without text first, as a title's), else its own paths.
pub fn read_collection(
    body: &[u8],
    images: Option<&[u8]>,
    ctx: &Context,
) -> Result<CollectionDetails, ReadError> {
    let v = parse(body)?;
    let tmdb = v
        .get("id")
        .and_then(Value::as_i64)
        .ok_or(ReadError::Shape("no id"))?;
    let name = text(&v, "name").ok_or(ReadError::Shape("no name"))?;
    let images = images.and_then(|b| parse(b).ok());
    let list = |key: &str| images.as_ref().and_then(|i| i.get(key));
    let parts = v.get("parts").map_or(0, |p| p.items().len());
    Ok(CollectionDetails {
        tmdb,
        name,
        overview: text(&v, "overview"),
        poster: choose(
            list("posters"),
            ctx,
            POSTER,
            Words::Language,
            text(&v, "poster_path"),
        ),
        backdrop: choose(
            list("backdrops"),
            ctx,
            ctx.backdrop_size(),
            Words::Without,
            text(&v, "backdrop_path"),
        ),
        logo: choose(list("logos"), ctx, LOGO, Words::Language, None),
        parts: u32::try_from(parts).unwrap_or(u32::MAX),
    })
}

/// A show's details (`/3/tv/{id}` with what is appended); its creators as its directors.
pub fn read_tv(body: &[u8], ctx: &Context) -> Result<TitleRecord, ReadError> {
    let v = parse(body)?;
    let tmdb = v
        .get("id")
        .and_then(Value::as_i64)
        .ok_or(ReadError::Shape("no id"))?;
    let title = text(&v, "name").ok_or(ReadError::Shape("no name"))?;
    let images = v.get("images");
    let first = date(v.get("first_air_date"));
    let cast = people(v.get("credits"), &[], &[]).cast;
    let creators = v
        .get("created_by")
        .map(Value::items)
        .unwrap_or_default()
        .iter()
        .filter_map(|p| Some((p.get("id")?.as_i64()?, text(p, "name")?)))
        .take(CREW)
        .collect();
    let runtime = v
        .get("episode_run_time")
        .map(Value::items)
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_u32)
        .find(|&r| r > 0);
    Ok(TitleRecord {
        tmdb,
        imdb: imdb(&v),
        original_title: text(&v, "original_name").filter(|o| *o != title),
        title,
        year: year_of(first.as_deref()),
        date: first,
        overview: text(&v, "overview"),
        runtime,
        genres: genres(&v),
        certification: show_rating(&v, ctx),
        poster: choose(
            images.and_then(|i| i.get("posters")),
            ctx,
            POSTER,
            Words::Language,
            text(&v, "poster_path"),
        ),
        backdrop: choose(
            images.and_then(|i| i.get("backdrops")),
            ctx,
            ctx.backdrop_size(),
            Words::Without,
            text(&v, "backdrop_path"),
        ),
        logo: choose(
            images.and_then(|i| i.get("logos")),
            ctx,
            LOGO,
            Words::Language,
            None,
        ),
        cast,
        directors: creators,
        writers: Vec::new(),
        collection: None,
    })
}

/// A show's extent as its details (`/3/tv/{id}`) give it: its seasons as TMDB counts them
/// (`number_of_seasons`), and its last year once it has ended (`status` "Ended" or
/// "Canceled": `last_air_date`'s year; none while it runs).
pub fn read_tv_span(body: &[u8]) -> Result<(Option<u16>, Option<u16>), ReadError> {
    let v = parse(body)?;
    let seasons = v
        .get("number_of_seasons")
        .and_then(Value::as_u32)
        .and_then(|n| u16::try_from(n).ok())
        .filter(|&n| n > 0);
    let ended = matches!(
        v.get("status").and_then(Value::as_text),
        Some("Ended" | "Canceled" | "Cancelled")
    );
    let last = ended
        .then(|| year_of(date(v.get("last_air_date")).as_deref()))
        .flatten();
    Ok((seasons, last))
}

/// A show's seasons as its details (`/3/tv/{id}`, [`Context::brief`] alike) list them:
/// each `season_number` with its `episode_count` (0 when not given), in their order, each
/// once, at most `max`.
pub fn read_tv_seasons(body: &[u8], max: usize) -> Result<Vec<(u16, u32)>, ReadError> {
    let v = parse(body)?;
    let mut out: Vec<(u16, u32)> = v
        .get("seasons")
        .map(Value::items)
        .unwrap_or_default()
        .iter()
        .filter_map(|s| {
            let n = u16::try_from(s.get("season_number")?.as_u32()?).ok()?;
            Some((
                n,
                s.get("episode_count").and_then(Value::as_u32).unwrap_or(0),
            ))
        })
        .collect();
    // stable: the first of a number listed twice kept
    out.sort_by_key(|(n, _)| *n);
    out.dedup_by_key(|(n, _)| *n);
    out.truncate(max);
    Ok(out)
}

/// A season with its episodes (`/3/tv/{id}/season/{n}`).
pub fn read_season(body: &[u8], ctx: &Context) -> Result<SeasonRecord, ReadError> {
    let v = parse(body)?;
    let number = v
        .get("season_number")
        .and_then(Value::as_i64)
        .and_then(|n| u16::try_from(n).ok())
        .ok_or(ReadError::Shape("no season number"))?;
    let episodes = v
        .get("episodes")
        .map(Value::items)
        .unwrap_or_default()
        .iter()
        .filter_map(|e| {
            let n = u16::try_from(e.get("episode_number")?.as_i64()?).ok()?;
            Some(EpisodeRecord {
                number: n,
                name: text(e, "name"),
                overview: text(e, "overview"),
                date: date(e.get("air_date")),
                runtime: e.get("runtime").and_then(Value::as_u32).filter(|&r| r > 0),
                still: text(e, "still_path")
                    .filter(|p| picture(STILL, p).is_some())
                    .map(|path| PictureRef { path, size: STILL }),
            })
        })
        .collect();
    let _ = ctx;
    Ok(SeasonRecord {
        number,
        name: text(&v, "name"),
        overview: text(&v, "overview"),
        date: date(v.get("air_date")),
        poster: text(&v, "poster_path")
            .filter(|p| picture(POSTER, p).is_some())
            .map(|path| PictureRef { path, size: POSTER }),
        episodes,
    })
}

/// A show's TVDB id from its `external_ids` (TMDB's answer to [`Context::tv_external_ids`],
/// or a details' appended one); none when TMDB has none.
pub fn read_tvdb_id(body: &[u8]) -> Option<u32> {
    let v = json::parse(body).ok()?;
    let ids = v.get("external_ids").unwrap_or(&v);
    ids.get("tvdb_id")?.as_u32().filter(|n| *n > 0)
}

#[cfg(test)]
pub(crate) mod tests;
