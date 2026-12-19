// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Films as the rows and lists show them (docs/decisions/0018-versions-and-collections.md).
//!
//! **Versions.** A film's files on the box that are one TMDB title (whatever their groups:
//! two spellings of a name matched to the same film are one) and the same part are its
//! versions ([`Version`]), in [`crate::versions`]' order and with its labels. A part is never
//! a version of another part: `cd1` and `cd2` stay two items, as before. A file not matched is
//! its own film. The version played last stands for the film (its item, its state, what
//! plays); one never played: the first in order. An item of a film with two or more versions
//! carries them all ([`Item::versions`]; none for one alone).
//!
//! **Collections.** A film's TMDB collection is kept with it (`titles.collection`), and the
//! collection itself once (`collections`: its name and pictures from a film's details, then
//! its own details, fetched by the matcher for each collection shown). A collection with two
//! or more of its films on the box is **shown** ([`CollectionEntry`]): in a row or a list of
//! films it takes its films' place, once, where the first of them would be in the list's
//! order (Recently added: its newest film's; Top rated: its best film's; a list by year, date
//! added, rating or runtime: its first film's in that order), and in the list by title at its
//! own name ([`Library::film_list`]). A collection with one film on the box isn't shown: the
//! film is. A film of a shown collection says so ([`Item::collection`]); the films in
//! progress ([`Library::resume_films`]) are films, never their collection. The films of a
//! collection on the box ([`Library::collection_films`]) come in release order.

use std::collections::hash_map::Entry::Vacant;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use super::meta::{CollectionRecord, PictureId, TitleKind};
use super::ratings::Span;
use super::{FileId, Item, Library, MAX_ITEMS, Order, Result, State, read_item};
use crate::recognise::Recognised;
use crate::sqlite::Value;
use crate::versions;

/// One of a film's versions: one of its files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub file: FileId,
    /// The file's full path on the box.
    pub path: PathBuf,
    /// The edition its name says, as recognised.
    pub edition: Option<String>,
    /// What its name says of its picture and source ([`versions::quality_tags`]).
    pub tags: Vec<&'static str>,
    /// What tells it from the film's other versions ([`versions::labels`]).
    pub label: String,
    pub state: State,
    /// Its length as its file's probe read it ([`Library::versions_to_probe`]), while the
    /// file is as it was then; none before, or when it has none.
    pub runtime_ms: Option<i64>,
}

/// A version whose length isn't known yet, for the probe ([`Library::versions_to_probe`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToProbe {
    pub file: FileId,
    /// The file's full path on the box.
    pub path: PathBuf,
    pub size: u64,
    pub mtime_ns: i64,
}

/// The collection a film belongs to, when it is shown (two or more of its films on the box).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionRef {
    /// TMDB's id of the collection.
    pub tmdb: i64,
    pub name: String,
}

/// A collection shown on the box, as a row or a list has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionEntry {
    /// TMDB's id of the collection.
    pub tmdb: i64,
    pub name: String,
    /// Once its own details were fetched.
    pub overview: Option<String>,
    pub poster: Option<PictureId>,
    pub backdrop: Option<PictureId>,
    pub logo: Option<PictureId>,
    /// How many films TMDB counts in it, once its own details were fetched.
    pub parts: Option<u32>,
    /// Its films on the box (each once, whatever its versions).
    pub films: u32,
    /// Its films' genres, each once, in release order of the films.
    pub genres: Vec<String>,
}

/// A row's or a list's entry of films.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    /// A film: the item of the version that stands for it, with its versions.
    Film(Box<Item>),
    /// A collection in place of its films.
    Collection(CollectionEntry),
}

/// A collection's own details, as TMDB's `/collection/{id}` (and its pictures) gave them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CollectionDetails {
    pub tmdb: i64,
    pub name: String,
    pub overview: Option<String>,
    pub poster: Option<super::meta::PictureRef>,
    pub backdrop: Option<super::meta::PictureRef>,
    pub logo: Option<super::meta::PictureRef>,
    /// How many films it lists.
    pub parts: u32,
}

/// The collections shown on the box, and the films of each
/// ([`Library::shown_collections`]).
#[derive(Clone, Debug, Default)]
pub struct Shown {
    /// A film's title id: its collection's TMDB id.
    by_title: HashMap<i64, i64>,
    entries: HashMap<i64, CollectionEntry>,
}

impl Shown {
    fn of(&self, item: &Item) -> Option<&CollectionEntry> {
        let t = film_title(item)?;
        self.entries.get(self.by_title.get(&t)?)
    }
}

/// What a film's versions are grouped by: its title and part; a file not matched alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Title(i64, Option<u8>),
    File(FileId),
}

/// The title of a matched film (none for an episode, a file not recognised or not matched).
fn film_title(item: &Item) -> Option<i64> {
    match (&item.what, &item.title, item.group) {
        (Recognised::Film(_), Some(t), Some((_, super::meta::MatchCode::Matched)))
            if t.kind == TitleKind::Film =>
        {
            Some(t.id)
        }
        _ => None,
    }
}

fn key_of(item: &Item) -> Key {
    let part = match &item.what {
        Recognised::Film(f) => f.part,
        Recognised::Episode(_) | Recognised::Unknown { .. } => None,
    };
    film_title(item).map_or(Key::File(item.file), |t| Key::Title(t, part))
}

/// The name of a file's path without its folders and extension.
fn name_of(item: &Item) -> String {
    let p = item.path.to_string_lossy();
    versions::bare_name(&p).to_string()
}

/// A film's versions (all its files of one title and part, any order) in order, with their
/// labels; and which of them stands for the film (the version played last, else the first).
fn versions_in_order(files: &[Item]) -> (Vec<Version>, usize) {
    let names: Vec<String> = files.iter().map(name_of).collect();
    let editions: Vec<Option<&str>> = files
        .iter()
        .map(|i| match &i.what {
            Recognised::Film(f) => f.edition.as_deref(),
            Recognised::Episode(_) | Recognised::Unknown { .. } => None,
        })
        .collect();
    let folders: Vec<String> = files
        .iter()
        .map(|i| {
            i.path
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
        .collect();
    let facts: Vec<versions::Facts<'_>> = names
        .iter()
        .zip(&editions)
        .zip(&folders)
        .map(|((n, e), d)| versions::Facts {
            name: n,
            edition: *e,
            folder: d,
        })
        .collect();
    let order = versions::order(&facts);
    let labels = versions::labels(&facts);
    let ordered: Vec<Version> = order
        .iter()
        .map(|&i| Version {
            file: files[i].file,
            path: files[i].path.clone(),
            edition: editions[i].map(str::to_string),
            tags: versions::quality_tags(&names[i]),
            label: labels[i].clone(),
            state: files[i].state,
            runtime_ms: None,
        })
        .collect();
    let stands = ordered
        .iter()
        .enumerate()
        .filter_map(|(k, v)| v.state.last_played.map(|t| (t, std::cmp::Reverse(k))))
        .max()
        .map_or(0, |(_, std::cmp::Reverse(k))| k);
    (ordered, stands)
}

/// The SQL key the list by title is in (`r.title COLLATE NOCASE`: ASCII folded).
fn title_key(item: &Item) -> String {
    match &item.what {
        Recognised::Film(f) => f.title.to_ascii_lowercase(),
        Recognised::Episode(e) => e.show.to_ascii_lowercase(),
        Recognised::Unknown { name } => name.to_ascii_lowercase(),
    }
}

/// A row's place: a film (an item of it, its versions read later) or a shown collection.
enum Slot {
    Film(Box<Item>),
    Collection(i64),
}

/// `items` grouped by film (title and part), for a whole list's versions.
fn files_by_key(items: &[Item]) -> HashMap<Key, Vec<Item>> {
    let mut all: HashMap<Key, Vec<Item>> = HashMap::new();
    for i in items {
        if let Key::Title(..) = key_of(i) {
            all.entry(key_of(i)).or_default().push(i.clone());
        }
    }
    all
}

/// The places of `items` (in order): each film once, with `collections` a shown
/// collection once in its films' place; by name when `by_name` (the order among equals
/// kept); at most `limit` (read no further once there are, unless all must be sorted).
fn slots(
    items: Vec<Item>,
    shown: &Shown,
    collections: bool,
    by_name: bool,
    limit: usize,
) -> Vec<Slot> {
    let mut seen: HashSet<Key> = HashSet::new();
    let mut seen_collections: HashSet<i64> = HashSet::new();
    let mut slots: Vec<(Slot, String)> = Vec::new();
    for item in items {
        if !by_name && slots.len() >= limit {
            break;
        }
        if collections && let Some(c) = shown.of(&item) {
            if seen_collections.insert(c.tmdb) {
                slots.push((Slot::Collection(c.tmdb), c.name.to_ascii_lowercase()));
            }
            continue;
        }
        if seen.insert(key_of(&item)) {
            let name = title_key(&item);
            slots.push((Slot::Film(Box::new(item)), name));
        }
    }
    if by_name {
        slots.sort_by(|a, b| a.1.cmp(&b.1));
    }
    slots.truncate(limit);
    slots.into_iter().map(|(s, _)| s).collect()
}

impl Library {
    /// Keeps a film's collection as its details name it (made, or its name and pictures
    /// updated while its own details haven't been fetched); returns its TMDB id. Inside
    /// [`Library::put_title`]'s transaction.
    pub(crate) fn collection_named(&mut self, c: &CollectionRecord, language: &str) -> Result<i64> {
        let poster = self.picture_ref(c.poster.as_ref())?;
        let backdrop = self.picture_ref(c.backdrop.as_ref())?;
        let pic = |p: Option<PictureId>| p.map_or(Value::Null, |p| Value::Int(p.0));
        self.stmt(
            "INSERT INTO collections (tmdb, name, poster, backdrop, language) \
             VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (tmdb) DO UPDATE SET \
             name = CASE WHEN collections.fetched IS NULL THEN excluded.name \
             ELSE collections.name END, \
             poster = CASE WHEN collections.fetched IS NULL OR collections.poster IS NULL \
             THEN coalesce(excluded.poster, collections.poster) ELSE collections.poster END, \
             backdrop = CASE WHEN collections.fetched IS NULL OR collections.backdrop IS NULL \
             THEN coalesce(excluded.backdrop, collections.backdrop) \
             ELSE collections.backdrop END",
        )?
        .execute(&[
            Value::Int(c.tmdb),
            Value::Text(&c.name),
            pic(poster),
            pic(backdrop),
            Value::Text(language),
        ])?;
        Ok(c.tmdb)
    }

    /// Keeps a collection's own details fetched in `language` at `now`, with its pictures'
    /// rows (a picture TMDB didn't give keeps the one a film's details named).
    pub fn put_collection(
        &mut self,
        c: &CollectionDetails,
        language: &str,
        now: i64,
    ) -> Result<()> {
        self.transaction(|lib| {
            let poster = lib.picture_ref(c.poster.as_ref())?;
            let backdrop = lib.picture_ref(c.backdrop.as_ref())?;
            let logo = lib.picture_ref(c.logo.as_ref())?;
            let pic = |p: Option<PictureId>| p.map_or(Value::Null, |p| Value::Int(p.0));
            lib.stmt(
                "INSERT INTO collections (tmdb, name, overview, poster, backdrop, logo, parts, \
                 language, fetched) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
                 ON CONFLICT (tmdb) DO UPDATE SET name = excluded.name, \
                 overview = excluded.overview, \
                 poster = coalesce(excluded.poster, collections.poster), \
                 backdrop = coalesce(excluded.backdrop, collections.backdrop), \
                 logo = excluded.logo, parts = excluded.parts, language = excluded.language, \
                 fetched = excluded.fetched",
            )?
            .execute(&[
                Value::Int(c.tmdb),
                Value::Text(&c.name),
                c.overview.as_deref().map_or(Value::Null, Value::Text),
                pic(poster),
                pic(backdrop),
                pic(logo),
                Value::Int(i64::from(c.parts)),
                Value::Text(language),
                Value::Int(now),
            ])?;
            Ok(())
        })
    }

    /// A collection TMDB had nothing usable for at `now`: kept as it is, not asked again
    /// until it is due as a fetched one is.
    pub fn collection_failed(&mut self, tmdb: i64, language: &str, now: i64) -> Result<()> {
        self.stmt("UPDATE collections SET fetched = ?2, language = ?3 WHERE tmdb = ?1")?
            .execute(&[Value::Int(tmdb), Value::Int(now), Value::Text(language)])?;
        Ok(())
    }

    /// The shown collections whose own details are to be fetched: never, in another
    /// language, or before `since`; at most `limit`, by TMDB id.
    pub fn collections_to_fetch(
        &mut self,
        language: &str,
        since: i64,
        limit: usize,
    ) -> Result<Vec<i64>> {
        let shown = self.shown()?;
        let mut due = self
            .stmt(
                "SELECT tmdb FROM collections WHERE fetched IS NULL OR fetched < ?1 \
                 OR language != ?2 ORDER BY tmdb",
            )?
            .query(&[Value::Int(since), Value::Text(language)], |r| r.int(0))?;
        due.retain(|t| shown.entries.contains_key(t));
        due.truncate(limit);
        Ok(due)
    }

    /// The collections shown on the box (two or more of their matched films there).
    fn shown(&mut self) -> Result<Shown> {
        let rows = self
            .stmt(
                "SELECT c.tmdb, c.name, c.overview, c.poster, c.backdrop, c.logo, c.parts, \
                 t.id, t.genres FROM collections c \
                 JOIN titles t ON t.collection = c.tmdb AND t.kind = 1 \
                 WHERE t.id IN (SELECT g.title FROM groups g JOIN recognised r ON r.grp = g.id \
                 JOIN files f ON f.id = r.file WHERE f.missing_since IS NULL AND g.state = 1 \
                 AND g.kind = 1 AND g.title IS NOT NULL) \
                 ORDER BY c.tmdb, t.date IS NULL, t.date, t.title COLLATE NOCASE, t.id",
            )?
            .query(&[], |r| {
                Ok((
                    CollectionEntry {
                        tmdb: r.int(0)?,
                        name: r.text(1)?,
                        overview: r.opt_text(2)?,
                        poster: r.opt_int(3)?.map(PictureId),
                        backdrop: r.opt_int(4)?.map(PictureId),
                        logo: r.opt_int(5)?.map(PictureId),
                        parts: r.opt_int(6)?.and_then(|p| u32::try_from(p).ok()),
                        films: 0,
                        genres: Vec::new(),
                    },
                    r.int(7)?,
                    r.text(8)?,
                ))
            })?;
        let mut shown = Shown::default();
        for (c, title, genres) in rows {
            let e = shown.entries.entry(c.tmdb).or_insert(c);
            e.films += 1;
            for g in genres.split('\n').filter(|g| !g.is_empty()) {
                if !e.genres.iter().any(|x| x == g) {
                    e.genres.push(g.to_string());
                }
            }
            shown.by_title.insert(title, e.tmdb);
        }
        shown.entries.retain(|_, e| e.films >= 2);
        let entries = &shown.entries;
        shown.by_title.retain(|_, c| entries.contains_key(c));
        Ok(shown)
    }

    /// Every file there of the matched film `title` (its versions of every part), as items.
    fn files_of_title(&mut self, title: i64) -> Result<Vec<Item>> {
        #[cfg(test)]
        {
            self.reads.titles += 1;
        }
        Ok(self
            .stmt(item_query!(
                "WHERE f.missing_since IS NULL AND r.kind = 1 AND g.state = 1 AND t.id = ?1 \
                 ORDER BY f.id"
            ))?
            .query(&[Value::Int(title)], read_item)?)
    }

    /// The films' versions and collections filled in (the module's comment): each matched
    /// film's item with its versions when it has two or more, and its shown collection.
    pub fn with_versions(&mut self, mut items: Vec<Item>) -> Result<Vec<Item>> {
        if !items.iter().any(|i| film_title(i).is_some()) {
            return Ok(items);
        }
        let shown = self.shown()?;
        let mut of_title: HashMap<i64, Vec<Item>> = HashMap::new();
        for item in &mut items {
            let Some(t) = film_title(item) else {
                continue;
            };
            if let Vacant(e) = of_title.entry(t) {
                e.insert(self.files_of_title(t)?);
            }
            let key = key_of(item);
            let files: Vec<Item> = of_title
                .get(&t)
                .map(|f| f.iter().filter(|i| key_of(i) == key).cloned().collect())
                .unwrap_or_default();
            item.versions = if files.len() >= 2 {
                let mut versions = versions_in_order(&files).0;
                self.fill_runtimes(&mut versions)?;
                versions
            } else {
                Vec::new()
            };
            item.collection = shown.of(item).map(|c| CollectionRef {
                tmdb: c.tmdb,
                name: c.name.clone(),
            });
        }
        Ok(items)
    }

    /// `items` (films in a row's or a list's order) as the row shows them (the module's
    /// comment): each film once, as its version that stands for it with its versions; with
    /// `collections`, a shown collection in place of its films; at most `limit` entries.
    /// `complete`: `items` holds every file of their titles (a whole list), else each kept
    /// title's are read. With `by_name`, the entries are put in order by name (a film's as
    /// the list by title has it, a collection's own), the films' order among equals kept.
    /// Versions and credits are read only for the entries kept.
    fn fold(
        &mut self,
        items: Vec<Item>,
        complete: bool,
        collections: bool,
        by_name: bool,
        limit: usize,
    ) -> Result<Vec<Entry>> {
        let shown = self.shown()?;
        let all = complete.then(|| files_by_key(&items));
        let kept = slots(items, &shown, collections, by_name, limit);
        self.entries(kept, all, &shown)
    }

    /// The collections shown on the box now, for [`Library::film_entries`] (read once for
    /// many calls: a search's hits).
    pub fn shown_collections(&mut self) -> Result<Shown> {
        self.shown()
    }

    /// The entries of `slots` (in order): a film's versions read (from `all`, else its
    /// title's files), the one that stands for it, its credits; a collection's entry.
    fn entries(
        &mut self,
        slots: Vec<Slot>,
        mut all: Option<HashMap<Key, Vec<Item>>>,
        shown: &Shown,
    ) -> Result<Vec<Entry>> {
        let mut read: HashMap<i64, Vec<Item>> = HashMap::new();
        let mut films: Vec<Item> = Vec::new();
        let mut order: Vec<std::result::Result<usize, i64>> = Vec::with_capacity(slots.len());
        for slot in slots {
            let item = match slot {
                Slot::Collection(c) => {
                    order.push(Err(c));
                    continue;
                }
                Slot::Film(item) => *item,
            };
            let key = key_of(&item);
            let files = match (key, all.as_mut()) {
                (Key::File(_), _) => Vec::new(),
                (Key::Title(..), Some(all)) => all.remove(&key).unwrap_or_default(),
                (Key::Title(t, _), None) => {
                    if let Vacant(e) = read.entry(t) {
                        e.insert(self.files_of_title(t)?);
                    }
                    read.get(&t)
                        .map(|f| f.iter().filter(|i| key_of(i) == key).cloned().collect())
                        .unwrap_or_default()
                }
            };
            let mut item = item;
            if files.len() >= 2 {
                let (mut versions, stands) = versions_in_order(&files);
                self.fill_runtimes(&mut versions)?;
                let file = versions[stands].file;
                if let Some(rep) = files.into_iter().find(|f| f.file == file) {
                    item = rep;
                }
                item.versions = versions;
            }
            item.collection = shown.of(&item).map(|c| CollectionRef {
                tmdb: c.tmdb,
                name: c.name.clone(),
            });
            order.push(Ok(films.len()));
            films.push(item);
        }
        let films = self.with_credits(films)?;
        let mut films: Vec<Option<Item>> = films.into_iter().map(Some).collect();
        let mut out = Vec::with_capacity(order.len());
        for o in order {
            match o {
                Ok(k) => {
                    if let Some(f) = films.get_mut(k).and_then(Option::take) {
                        out.push(Entry::Film(Box::new(f)));
                    }
                }
                Err(c) => {
                    if let Some(c) = shown.entries.get(&c) {
                        out.push(Entry::Collection(c.clone()));
                    }
                }
            }
        }
        Ok(out)
    }

    /// A row's `limit` entries from files read in its order a page at a time (`read`: at
    /// most so many files), a page larger only while the entries fall short and there are
    /// more files: what a row reads grows with `limit`, not with the library.
    fn row_of(
        &mut self,
        limit: usize,
        mut read: impl FnMut(&mut Library, usize) -> Result<Vec<Item>>,
    ) -> Result<Vec<Entry>> {
        let shown = self.shown()?;
        let mut page = limit.saturating_mul(2).saturating_add(16).min(MAX_ITEMS);
        loop {
            let items = read(self, page)?;
            self.counted_rows(items.len());
            let more = items.len() >= page && page < MAX_ITEMS;
            let kept = slots(items, &shown, true, false, limit);
            if kept.len() >= limit || !more {
                return self.entries(kept, None, &shown);
            }
            page = page.saturating_mul(4).min(MAX_ITEMS);
        }
    }

    /// Rows read by the films' rows and lists (tests count them).
    fn counted_rows(&mut self, _n: usize) {
        #[cfg(test)]
        {
            self.reads.rows += _n;
        }
    }

    /// The films in progress, the last played first, at most `limit`: a film whose version
    /// played last is started and not finished, as that version (never its collection).
    pub fn resume_films(&mut self, limit: usize) -> Result<Vec<Item>> {
        let mut page = limit.saturating_mul(2).saturating_add(16).min(MAX_ITEMS);
        let mut read: HashMap<i64, Option<FileId>> = HashMap::new();
        let out = loop {
            let started = self.resume_files(super::Kind::Films, page)?;
            self.counted_rows(started.len());
            let more = started.len() >= page && page < MAX_ITEMS;
            let mut out = Vec::new();
            for item in started {
                if out.len() == limit {
                    break;
                }
                if let Some(t) = film_title(&item) {
                    if let Vacant(e) = read.entry(t) {
                        let last = self
                            .files_of_title(t)?
                            .iter()
                            .filter_map(|f| f.state.last_played.map(|at| (at, f.file)))
                            .max()
                            .map(|(_, f)| f);
                        e.insert(last);
                    }
                    if read
                        .get(&t)
                        .copied()
                        .flatten()
                        .is_some_and(|f| f != item.file)
                    {
                        continue;
                    }
                }
                out.push(item);
            }
            if out.len() >= limit || !more {
                break out;
            }
            page = page.saturating_mul(4).min(MAX_ITEMS);
        };
        let out = self.with_versions(out)?;
        self.with_credits(out)
    }

    /// The films added last, a film at its newest file, a shown collection at its newest
    /// film's; at most `limit` entries.
    pub fn recent_films(&mut self, limit: usize) -> Result<Vec<Entry>> {
        self.row_of(limit, |lib, n| lib.recent_files(super::Kind::Films, n))
    }

    /// Every film there in `order` (the module's comment), at most `limit` entries, and
    /// whether there are more. The list is read whole (by title, a collection is placed by
    /// its own name), up to twice `limit` files; versions and credits only for what is kept.
    pub fn film_list(&mut self, order: Order, limit: usize) -> Result<(Vec<Entry>, bool)> {
        let cap = limit.saturating_mul(2).max(1);
        let files = self.list_files(super::Kind::Films, order, cap)?;
        self.counted_rows(files.len());
        let shown = self.shown()?;
        let cut = files.len() >= cap;
        let all = files_by_key(&files);
        let mut kept = slots(
            files,
            &shown,
            true,
            order == Order::Title,
            limit.saturating_add(1),
        );
        let more = cut || kept.len() > limit;
        kept.truncate(limit);
        Ok((self.entries(kept, Some(all), &shown)?, more))
    }

    /// "Top of the year" for films as a row shows it: [`Library::top_films`]' films, a
    /// shown collection at its best film's place; at most `limit` entries.
    pub fn top_film_entries(&mut self, now: i64, limit: usize) -> Result<Vec<Entry>> {
        let films = self.top_film_items(now)?;
        self.fold(films, false, true, false, limit)
    }

    /// "Top rated" in `window` for films as a row shows it: [`Library::top_rated_films`]'
    /// films, a shown collection at its best film's place; at most `limit` entries.
    pub fn top_rated_film_entries(
        &mut self,
        now: i64,
        window: crate::explore::Window,
        by: tern_core::prefs::RatingSource,
        limit: usize,
    ) -> Result<Vec<Entry>> {
        let films = self.top_rated_film_items(Span::at(window, now), by)?;
        self.fold(films, false, true, false, limit)
    }

    /// The films of `files` (a search's hits, in its order; one missing left out) as a row
    /// shows them: each film once, a shown collection (of `shown`) in place of its films.
    pub fn film_entries(&mut self, shown: &Shown, files: &[FileId]) -> Result<Vec<Entry>> {
        let mut items = Vec::with_capacity(files.len());
        for f in files {
            let found = self
                .stmt(item_query!("WHERE f.id = ?1 AND f.missing_since IS NULL"))?
                .query_one(&[Value::Int(f.0)], read_item)?;
            items.extend(found);
        }
        let all = None;
        let kept = slots(items, shown, true, false, files.len());
        self.entries(kept, all, shown)
    }

    /// The versions' lengths their files' probes read, while each file is as it was then.
    fn fill_runtimes(&mut self, versions: &mut [Version]) -> Result<()> {
        for v in versions {
            v.runtime_ms = self
                .stmt(
                    "SELECT x.runtime_ms FROM runtimes x JOIN files f ON f.id = x.file \
                     WHERE x.file = ?1 AND x.size = f.size AND x.mtime = f.mtime",
                )?
                .query(&[Value::Int(v.file.0)], |r| r.opt_int(0))?
                .into_iter()
                .next()
                .flatten();
        }
        Ok(())
    }

    /// At most `limit` files whose length the probe hasn't read as they are now, of the films
    /// with two or more versions on the box (the module's comment: one title and part), the
    /// files there only; in the order they came to the store.
    pub fn versions_to_probe(&mut self, limit: usize) -> Result<Vec<ToProbe>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        Ok(self
            .stmt(
                "SELECT f.id, p.root, f.path, f.size, f.mtime FROM files f \
                 JOIN places p ON p.id = f.place JOIN recognised r ON r.file = f.id \
                 JOIN groups g ON g.id = r.grp JOIN titles t ON t.id = g.title \
                 WHERE f.missing_since IS NULL AND r.kind = 1 AND g.state = 1 AND t.kind = 1 \
                 AND NOT EXISTS (SELECT 1 FROM runtimes x WHERE x.file = f.id \
                     AND x.size = f.size AND x.mtime = f.mtime) \
                 AND EXISTS (SELECT 1 FROM files f2 JOIN recognised r2 ON r2.file = f2.id \
                     JOIN groups g2 ON g2.id = r2.grp \
                     WHERE f2.id <> f.id AND f2.missing_since IS NULL AND r2.kind = 1 \
                     AND g2.state = 1 AND g2.title = t.id AND r2.part IS r.part) \
                 ORDER BY f.id LIMIT ?1",
            )?
            .query(&[Value::Int(limit)], |r| {
                Ok(ToProbe {
                    file: FileId(r.int(0)?),
                    path: super::full_path(&r.blob(1)?, &r.blob(2)?),
                    size: u64::try_from(r.int(3)?).unwrap_or(0),
                    mtime_ns: r.int(4)?,
                })
            })?)
    }

    /// Keeps `file`'s length as its probe read it at `size` and `mtime_ns` (none: it has
    /// none); false, nothing kept, when the file is no longer so (changed or gone since).
    pub fn put_runtime(
        &mut self,
        file: FileId,
        size: u64,
        mtime_ns: i64,
        runtime_ms: Option<i64>,
    ) -> Result<bool> {
        let n = self
            .stmt(
                "INSERT INTO runtimes (file, size, mtime, runtime_ms) \
                 SELECT id, size, mtime, ?4 FROM files WHERE id = ?1 AND size = ?2 AND mtime = ?3 \
                 ON CONFLICT (file) DO UPDATE SET size = excluded.size, mtime = excluded.mtime, \
                 runtime_ms = excluded.runtime_ms",
            )?
            .execute(&[
                Value::Int(file.0),
                Value::Int(i64::try_from(size).unwrap_or(i64::MAX)),
                Value::Int(mtime_ns),
                runtime_ms.map_or(Value::Null, Value::Int),
            ])?;
        Ok(n > 0)
    }

    /// A shown collection and its films on the box in release order (the earliest first;
    /// those without a date last, by title), each film as a row has it (its version that
    /// stands for it, with its versions); none when it isn't shown.
    pub fn collection_films(&mut self, tmdb: i64) -> Result<Option<(CollectionEntry, Vec<Item>)>> {
        let shown = self.shown()?;
        let Some(c) = shown.entries.get(&tmdb).cloned() else {
            return Ok(None);
        };
        let titles = self
            .stmt(
                "SELECT t.id FROM titles t WHERE t.kind = 1 AND t.collection = ?1 \
                 ORDER BY t.date IS NULL, t.date, t.title COLLATE NOCASE, t.id",
            )?
            .query(&[Value::Int(tmdb)], |r| r.int(0))?;
        let mut files = Vec::new();
        for t in titles {
            if shown.by_title.get(&t) == Some(&tmdb) {
                let mut of = self.files_of_title(t)?;
                of.sort_by_key(|i| {
                    let part = match &i.what {
                        Recognised::Film(f) => f.part,
                        Recognised::Episode(_) | Recognised::Unknown { .. } => None,
                    };
                    (part, i.file)
                });
                files.extend(of);
            }
        }
        let films = self
            .fold(files, true, false, false, usize::MAX)?
            .into_iter()
            .filter_map(|e| match e {
                Entry::Film(i) => Some(*i),
                Entry::Collection(_) => None,
            })
            .collect();
        Ok(Some((c, films)))
    }

    /// The film a collection's entry plays: its film played last while that one isn't
    /// watched, else its first film not watched, else its first; none when the collection
    /// isn't shown.
    pub fn collection_pick(&mut self, tmdb: i64) -> Result<Option<Item>> {
        let Some((_, films)) = self.collection_films(tmdb)? else {
            return Ok(None);
        };
        let last = films
            .iter()
            .filter(|f| f.state.last_played.is_some())
            .max_by_key(|f| f.state.last_played)
            .filter(|f| !f.state.watched);
        Ok(last
            .or_else(|| films.iter().find(|f| !f.state.watched))
            .or_else(|| films.first())
            .cloned())
    }
}

#[cfg(test)]
mod tests;
