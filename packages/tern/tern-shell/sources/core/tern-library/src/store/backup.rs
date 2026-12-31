// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What the weekly backup takes of the store and puts back
//! (docs/decisions/0023-weekly-backup.md): the user's marks ([`Mark`], one a file) and the
//! user's choices ([`Choices`]), read whole, and restored each in one transaction.
//!
//! # The marks
//!
//! **Which file a mark is.** Its full path; else its title ([`Which`] of a kind), known by
//! TMDB's id, or by name and year where one of the two has no id. A film's part, an episode's
//! numbers (`2x5`; a file with two episodes is `2x5,6`, and is that file only), an episode's
//! date, or for one with neither and for a file not recognised its file's name, are part of
//! the title. Of a title's several versions each keeps its own: the pairs with the most alike
//! come first (the file's name, the folders above it, the size, the edition, what the name
//! says of the quality).
//!
//! **What a restore does** ([`Library::restore_marks`]; [`Library::look_marks`] says the same
//! numbers and changes nothing: one plan for both). Every title the backup knew is as it was:
//! - a file the backup knew gets its marks of then, or none;
//! - with fewer versions there now than then, those there get the marks played last (they
//!   were what the film showed), and one left without any gets those of a version gone;
//! - a version come since of such a title loses its marks: the title would show them;
//! - a title come since is left alone;
//! - marks with no file there wait (`waiting_marks`), those of a file marked missing too (its
//!   row goes after a while).
//!
//! What wasn't in the library when the backup was made (`Mark::waiting`: its file missing, or
//! its marks waiting) is put only on a file without marks.
//!
//! **Marks that wait** are put on a file, in the transaction that finds it again, when it is
//! recognised, when its group is matched to a title and when it is back at its path
//! ([`Library::settle`]), and go: also when it has a row of marks of its own, which stays. The
//! marks of a version gone, whose title is there, wait for that path only (`path_only`): its
//! other versions have what the restore gave them.
//!
//! # The choices
//!
//! When a file was added, what a folder was said to hold, and the artwork picked, by TMDB's
//! id and its picture's path there. Those of a file, a folder or a title not there wait too
//! (`waiting_choices`), until the scan adds the file or the folder, or the title is fetched.
//! A date waits only while its folder wasn't scanned whole yet: past that the file is gone,
//! and one put there later is new.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use super::meta::{MatchCode, TitleKind};
use super::{FileId, Library, PlaceId, Result, State, normal, to_i64, to_u64};
use crate::recognise::PlaceKind;
use crate::search::fold;
use crate::sqlite::{self, Row, Value};
use crate::tmdb::api::{self, POSTER};
use crate::versions::{bare_name, quality_tags};

/// What a file is, as far as its marks go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Sort {
    /// Not recognised.
    File,
    Film,
    Episode,
}

impl Sort {
    pub fn code(self) -> i64 {
        match self {
            Sort::File => 0,
            Sort::Film => 1,
            Sort::Episode => 2,
        }
    }

    pub fn from_code(code: i64) -> Option<Sort> {
        [Sort::File, Sort::Film, Sort::Episode]
            .into_iter()
            .find(|s| s.code() == code)
    }
}

/// A name and a year.
pub type Named = (String, Option<i64>);

/// A file with the user's marks, and all that says which title it is. Its `Debug` has neither.
#[derive(Clone, PartialEq, Eq)]
pub struct Mark {
    /// Its full path on the box, as the file system has it.
    pub path: Vec<u8>,
    pub size: u64,
    pub sort: Sort,
    /// Which film, episode or file (the module's comment): `part 2`, `2x5,6`, `2026-12-31`,
    /// `file name`; empty for a film of one part.
    pub which: String,
    pub edition: Option<String>,
    /// The film's TMDB id, or the show's.
    pub tmdb: Option<i64>,
    /// The film's or the show's name as its file's gave it.
    pub name: Named,
    /// As TMDB has it.
    pub title: Option<Named>,
    pub state: State,
    /// It wasn't in the library: its file was missing, or its marks waited for one.
    pub waiting: bool,
}

impl std::fmt::Debug for Mark {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Mark({:?})", self.sort)
    }
}

impl State {
    /// Whether the user left anything of it: watched, part way, or ever played.
    pub fn marked(&self) -> bool {
        self.watched || self.position_ms > 0 || self.play_count > 0 || self.last_played.is_some()
    }

    /// The same marks (the length is the file's).
    fn same_marks(&self, other: &State) -> bool {
        State {
            duration_ms: None,
            ..*self
        } == State {
            duration_ms: None,
            ..*other
        }
    }
}

/// How alike two files of one title are, the larger the more.
type Alike = (usize, bool, bool, bool);

impl Mark {
    fn file_name(&self) -> &[u8] {
        self.path.rsplit(|&b| b == b'/').next().unwrap_or(&[])
    }

    fn alike(&self, other: &Mark) -> Alike {
        let ends = |m: &'_ Mark| -> Vec<Vec<u8>> {
            m.path.rsplit(|&b| b == b'/').map(<[u8]>::to_vec).collect()
        };
        let tags = |m: &Mark| quality_tags(bare_name(&String::from_utf8_lossy(m.file_name())));
        (
            ends(self)
                .iter()
                .zip(&ends(other))
                .take_while(|(a, b)| a == b)
                .count(),
            self.size == other.size,
            self.edition == other.edition,
            tags(self) == tags(other),
        )
    }

    fn names(&self) -> impl Iterator<Item = Named> + '_ {
        std::iter::once(&self.name)
            .chain(&self.title)
            .map(|(name, year)| (fold(name), *year))
    }

    /// Whether both are one title (the module's comment).
    fn same_title(&self, other: &Mark) -> bool {
        self.sort == other.sort
            && self.which == other.which
            && match (self.tmdb, other.tmdb) {
                (Some(a), Some(b)) => a == b,
                _ => self.names().any(|a| other.names().any(|b| a == b)),
            }
    }

    /// The marks for the file `to`: of another file, its length isn't.
    fn state_for(&self, to: &Mark) -> State {
        State {
            duration_ms: self
                .state
                .duration_ms
                .filter(|_| self.size == to.size && self.size > 0),
            ..self.state
        }
    }
}

/// What a title is known by: TMDB's id, or a name and a year.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Who {
    Id(i64),
    Name(Named),
}

/// One title: a film's part, an episode, a file.
type Class = (Sort, String, Who);

/// The titles of `marks`: one without an id is the title with that name and year, if one only
/// has it.
fn classes<'a>(marks: impl Iterator<Item = &'a Mark> + Clone) -> impl Fn(&Mark) -> Class {
    let mut ids: HashMap<(Sort, Named), BTreeSet<i64>> = HashMap::new();
    for m in marks {
        if let Some(id) = m.tmdb {
            for name in m.names() {
                ids.entry((m.sort, name)).or_default().insert(id);
            }
        }
    }
    move |m| {
        let who = match m.tmdb {
            Some(id) => Who::Id(id),
            None => {
                let name = (fold(&m.name.0), m.name.1);
                match ids.get(&(m.sort, name.clone())) {
                    Some(of) if of.len() == 1 => {
                        of.first().map_or(Who::Name(name), |&id| Who::Id(id))
                    }
                    _ => Who::Name(name),
                }
            }
        };
        (m.sort, m.which.clone(), who)
    }
}

/// How many titles (films and episodes) `marks` has anything of.
pub fn titles_marked(marks: &[Mark]) -> u32 {
    let class = classes(marks.iter());
    let marked = marks.iter().filter(|m| m.state.marked());
    count(marked.map(class).collect::<HashSet<Class>>().len())
}

/// What restoring the marks does, in titles (films and episodes), as
/// `tern_api::backup::Marks` says them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub changed: u32,
    pub gone: u32,
    pub since: u32,
}

/// A file there or missing now.
struct Now {
    id: FileId,
    there: bool,
    /// Whether it has a row of marks at all, if of none.
    own: bool,
    mark: Mark,
}

/// What a restore of the marks writes.
#[derive(Default)]
struct Plan {
    set: Vec<(FileId, State)>,
    /// Waiting now, and known to the backup: they go.
    known: Vec<Vec<u8>>,
    /// To wait: which of the backup's, and whether for its path only.
    wait: Vec<(usize, bool)>,
    counts: Counts,
}

/// Pairs `old` with `new` (one title's), each once, the most alike first; of more old ones
/// than new, those that were in the library, then those played last.
fn pair(old: &[(usize, &Mark)], new: &[(usize, &Mark)]) -> Vec<(usize, usize)> {
    let mut old: Vec<(usize, &Mark)> = old.to_vec();
    old.sort_by_key(|(i, m)| {
        let last = m.state.last_played.unwrap_or(i64::MIN);
        (std::cmp::Reverse((!m.waiting, m.state.marked(), last)), *i)
    });
    old.truncate(new.len());
    let mut pairs: Vec<(Alike, usize, usize)> = Vec::new();
    for (i, a) in &old {
        for (j, b) in new {
            pairs.push((a.alike(b), *i, *j));
        }
    }
    pairs.sort_by(|a, b| b.0.cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    let (mut from, mut to) = (HashSet::new(), HashSet::new());
    let mut out = Vec::new();
    for (_, i, j) in pairs {
        if !from.contains(&i) && !to.contains(&j) {
            from.insert(i);
            to.insert(j);
            out.push((i, j));
        }
    }
    out
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// What restoring `old`, a backup's, does to `now` and to what waits (the module's comment).
fn plan(old: &[Mark], now: &[Now], waiting: &[Mark]) -> Plan {
    let class = classes(old.iter().chain(now.iter().map(|n| &n.mark)).chain(waiting));
    let old_class: Vec<Class> = old.iter().map(&class).collect();
    let now_class: Vec<Class> = now.iter().map(|n| class(&n.mark)).collect();

    // by the path, then the titles' versions among themselves
    let mut placed: Vec<Option<usize>> = vec![None; old.len()];
    let mut from: Vec<Option<usize>> = vec![None; now.len()];
    let mut at: HashMap<&[u8], Vec<usize>> = HashMap::new();
    for (j, n) in now.iter().enumerate().rev() {
        at.entry(&n.mark.path).or_default().push(j);
    }
    for (i, m) in old.iter().enumerate() {
        if let Some(j) = at.get_mut(m.path.as_slice()).and_then(Vec::pop) {
            placed[i] = Some(j);
            from[j] = Some(i);
        }
    }
    let mut titles: HashMap<&Class, (Vec<usize>, Vec<usize>)> = HashMap::new();
    for (i, c) in old_class.iter().enumerate() {
        titles.entry(c).or_default().0.push(i);
    }
    for (j, c) in now_class.iter().enumerate() {
        titles.entry(c).or_default().1.push(j);
    }
    for (olds, nows) in titles.values() {
        for there in [true, false] {
            let left: Vec<_> = olds
                .iter()
                .filter(|&&i| placed[i].is_none())
                .map(|&i| (i, &old[i]))
                .collect();
            let free: Vec<_> = nows
                .iter()
                .filter(|&&j| from[j].is_none() && now[j].there == there)
                .map(|&j| (j, &now[j].mark))
                .collect();
            for (i, j) in pair(&left, &free) {
                placed[i] = Some(j);
                from[j] = Some(i);
            }
        }
    }
    let is_there = |i: usize| placed[i].is_some_and(|j| now[j].there);

    let mut plan = Plan::default();
    let mut changed: HashSet<&Class> = HashSet::new();
    let mut since: HashSet<&Class> = HashSet::new();
    let mut target: Vec<Option<State>> = Vec::with_capacity(now.len());
    for (j, n) in now.iter().enumerate() {
        let knew = titles
            .get(&now_class[j])
            .is_some_and(|(olds, _)| olds.iter().any(|&i| !old[i].waiting));
        target.push(match from[j] {
            Some(i) if old[i].waiting && n.own => None,
            Some(i) => Some(old[i].state_for(&n.mark)),
            None => knew.then(State::default),
        });
    }
    // what a version gone had, on one there that would have none
    for (olds, nows) in titles.values() {
        let lost = olds
            .iter()
            .filter(|&&i| old[i].state.marked() && !old[i].waiting && !is_there(i))
            .max_by_key(|&&i| (old[i].state.last_played, std::cmp::Reverse(i)));
        let bare = nows
            .iter()
            .filter(|&&j| now[j].there && target[j].is_some_and(|s| !s.marked()));
        if let Some(&i) = lost
            && let Some(&j) =
                bare.max_by_key(|&&j| (old[i].alike(&now[j].mark), std::cmp::Reverse(j)))
        {
            target[j] = Some(old[i].state_for(&now[j].mark));
        }
    }
    // the same marks a title waiting then had: it got them from there
    let from_then =
        |j: usize, n: &Now| from[j].is_some_and(|i| old[i].state.same_marks(&n.mark.state));
    for (j, n) in now.iter().enumerate() {
        match target[j] {
            Some(to) => {
                if to != n.mark.state {
                    plan.set.push((n.id, to));
                }
                if n.there && !to.same_marks(&n.mark.state) {
                    changed.insert(&now_class[j]);
                }
            }
            None if n.there && n.mark.state.marked() && !from_then(j, n) => {
                since.insert(&now_class[j]);
            }
            None => {}
        }
    }
    let here: HashSet<&Class> = (now.iter().zip(&now_class))
        .filter_map(|(n, c)| n.there.then_some(c))
        .collect();
    let mut gone: HashSet<&Class> = HashSet::new();
    for (i, m) in old.iter().enumerate() {
        if m.state.marked() && !is_there(i) {
            let title_there = here.contains(&old_class[i]);
            if !title_there {
                gone.insert(&old_class[i]);
            }
            plan.wait.push((i, title_there));
        }
    }
    let paths: HashSet<&[u8]> = old.iter().map(|m| m.path.as_slice()).collect();
    for w in waiting {
        if paths.contains(w.path.as_slice())
            || titles.get(&class(w)).is_some_and(|t| !t.0.is_empty())
        {
            plan.known.push(w.path.clone());
        }
    }
    plan.counts = Counts {
        changed: count(changed.len()),
        gone: count(gone.len()),
        since: count(since.len()),
    };
    plan
}

/// The columns [`read_mark`] reads, of a file's row.
macro_rules! file_marks {
    ($rest:literal) => {
        concat!(
            "SELECT p.root, f.path, f.size, coalesce(r.kind, 0), r.edition, \
             coalesce(t.tmdb, r.tmdb), coalesce(r.title, ''), r.year, t.title, t.year, \
             s.position_ms, s.duration_ms, s.watched, s.last_played, s.play_count, \
             r.part, r.season, r.episodes, r.air_date, f.id, f.missing_since IS NULL, \
             s.file IS NOT NULL \
             FROM files f JOIN places p ON p.id = f.place \
             LEFT JOIN recognised r ON r.file = f.id \
             LEFT JOIN groups g ON g.id = r.grp AND g.state = 1 \
             LEFT JOIN titles t ON t.id = g.title \
             LEFT JOIN user_state s ON s.file = f.id ",
            $rest
        )
    };
}

/// The same of a waiting mark's.
macro_rules! waiting_marks {
    ($rest:literal) => {
        concat!(
            "SELECT NULL, path, size, kind, edition, tmdb, name, year, title, title_year, \
             position_ms, duration_ms, watched, last_played, play_count, which \
             FROM waiting_marks ",
            $rest
        )
    };
}

fn read_mark(r: &Row<'_>) -> sqlite::Result<Mark> {
    let title = r.opt_text(8)?;
    Ok(Mark {
        path: r.blob(1)?,
        size: to_u64(r.int(2)?),
        sort: Sort::from_code(r.int(3)?).unwrap_or(Sort::File),
        which: String::new(),
        edition: r.opt_text(4)?,
        tmdb: r.opt_int(5)?,
        name: (r.text(6)?, r.opt_int(7)?),
        title: match title {
            Some(t) => Some((t, r.opt_int(9)?)),
            None => None,
        },
        state: State {
            position_ms: r.opt_int(10)?.unwrap_or(0),
            duration_ms: r.opt_int(11)?,
            watched: r.opt_int(12)?.unwrap_or(0) != 0,
            last_played: r.opt_int(13)?,
            play_count: r.opt_int(14)?.unwrap_or(0),
        },
        waiting: false,
    })
}

fn read_waiting(r: &Row<'_>) -> sqlite::Result<Mark> {
    Ok(Mark {
        which: r.text(15)?,
        waiting: true,
        ..read_mark(r)?
    })
}

fn read_now(r: &Row<'_>) -> sqlite::Result<Now> {
    let mut mark = read_mark(r)?;
    let root = PathBuf::from(OsStr::from_bytes(&r.blob(0)?));
    mark.path = full(&root, &mark.path);
    let file = || {
        let name = String::from_utf8_lossy(mark.file_name()).into_owned();
        format!("file {}", bare_name(&name).to_lowercase())
    };
    let (part, season) = (r.opt_int(15)?, r.opt_int(16)?);
    let episodes = r.opt_text(17)?.unwrap_or_default();
    mark.which = match mark.sort {
        Sort::File => file(),
        Sort::Film => part.map(|p| format!("part {p}")).unwrap_or_default(),
        Sort::Episode => match (episodes.is_empty(), r.opt_text(18)?) {
            (false, _) => format!(
                "{}x{episodes}",
                season.map(|s| s.to_string()).unwrap_or_default()
            ),
            (true, Some(date)) => date,
            (true, None) => file(),
        },
    };
    if mark.sort == Sort::File {
        // nothing but its file's name names it
        mark.name = (String::new(), None);
    }
    let there = r.int(20)? != 0;
    mark.waiting = !there;
    Ok(Now {
        id: FileId(r.int(19)?),
        there,
        own: r.int(21)? != 0,
        mark,
    })
}

fn full(root: &Path, rel: &[u8]) -> Vec<u8> {
    root.join(OsStr::from_bytes(rel))
        .into_os_string()
        .into_encoded_bytes()
}

fn int(v: Option<i64>) -> Value<'static> {
    v.map_or(Value::Null, Value::Int)
}

fn text(v: Option<&str>) -> Value<'_> {
    v.map_or(Value::Null, Value::Text)
}

/// The artwork the user picked for a title, by its pictures' paths at TMDB.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picked {
    pub film: bool,
    pub tmdb: i64,
    pub poster: Option<String>,
    pub backdrop: Option<String>,
}

impl Picked {
    fn any(&self) -> bool {
        self.poster.is_some() || self.backdrop.is_some()
    }

    fn key(&self) -> String {
        format!("{} {}", if self.film { 1 } else { 2 }, self.tmdb)
    }
}

/// The user's choices in the library. Its `Debug` has no path.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Choices {
    /// When each file was added (s since the epoch), by its full path.
    pub added: Vec<(Vec<u8>, i64)>,
    /// What each folder was said to hold, by its path.
    pub folders: Vec<(Vec<u8>, PlaceKind)>,
    /// Every title known, with what was picked of it, if anything.
    pub titles: Vec<Picked>,
}

impl std::fmt::Debug for Choices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Choices")
            .field("added", &self.added.len())
            .field("folders", &self.folders.len())
            .field("titles", &self.titles.len())
            .finish()
    }
}

impl Choices {
    /// How many were made: the folders said to hold something, the titles picked for.
    pub fn made(&self) -> u32 {
        let folders = self.folders.iter().filter(|f| f.1 != PlaceKind::Auto);
        count(folders.count() + self.titles.iter().filter(|t| t.any()).count())
    }
}

/// `waiting_choices.what`.
const ADDED: i64 = 1;
const FOLDER: i64 = 2;
const PICKED: i64 = 3;

impl Library {
    /// The latest time the library knows of (s since the epoch): of a play, a file added, a
    /// title fetched. A clock behind it isn't set.
    pub fn latest_time(&mut self) -> Result<Option<i64>> {
        Ok(self
            .stmt(
                "SELECT max(at) FROM (SELECT max(last_played) AS at FROM user_state \
                 UNION ALL SELECT max(first_seen) FROM files \
                 UNION ALL SELECT max(fetched) FROM titles)",
            )?
            .query_one(&[], |r| r.opt_int(0))?
            .flatten())
    }

    // ---- the marks ----

    /// Every file's marks (none too: that is known then), and those that wait.
    pub fn marks(&mut self) -> Result<Vec<Mark>> {
        let (now, waiting) = self.transaction(Library::marks_now)?;
        let paths: HashSet<Vec<u8>> = now.iter().map(|n| n.mark.path.clone()).collect();
        let mut marks: Vec<Mark> = now.into_iter().map(|n| n.mark).collect();
        // a title that wasn't there is known by its marks only
        marks.retain(|m| !m.waiting || m.state.marked());
        // those of a file only missing are its row's already
        marks.extend(waiting.into_iter().filter(|w| !paths.contains(&w.path)));
        Ok(marks)
    }

    fn marks_now(&mut self) -> Result<(Vec<Now>, Vec<Mark>)> {
        let now = self
            .stmt(file_marks!("ORDER BY f.id"))?
            .query(&[], read_now)?;
        let waiting = self
            .stmt(waiting_marks!("ORDER BY id"))?
            .query(&[], read_waiting)?;
        Ok((now, waiting))
    }

    /// What [`Library::restore_marks`] would do.
    pub fn look_marks(&mut self, old: &[Mark]) -> Result<Counts> {
        let (now, waiting) = self.transaction(Library::marks_now)?;
        Ok(plan(old, &now, &waiting).counts)
    }

    /// Puts a backup's marks back (the module's comment), all or none of them.
    pub fn restore_marks(&mut self, old: &[Mark]) -> Result<Counts> {
        self.transaction(|lib| {
            let (now, waiting) = lib.marks_now()?;
            let plan = plan(old, &now, &waiting);
            for (file, state) in &plan.set {
                lib.put_state(*file, state)?;
            }
            for path in &plan.known {
                lib.stmt("DELETE FROM waiting_marks WHERE path = ?1")?
                    .execute(&[Value::Blob(path)])?;
            }
            for &(i, path_only) in &plan.wait {
                if let Some(mark) = old.get(i) {
                    lib.wait_mark(mark, path_only)?;
                }
            }
            Ok(plan.counts)
        })
    }

    /// `file`'s marks are `state`; a row only when there are any.
    fn put_state(&mut self, file: FileId, state: &State) -> Result<()> {
        if !state.marked() && state.duration_ms.is_none() {
            self.stmt("DELETE FROM user_state WHERE file = ?1")?
                .execute(&[Value::Int(file.0)])?;
            return Ok(());
        }
        self.stmt(
            "INSERT OR REPLACE INTO user_state (file, position_ms, duration_ms, watched, \
             last_played, play_count) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?
        .execute(&[
            Value::Int(file.0),
            Value::Int(state.position_ms.max(0)),
            int(state.duration_ms),
            Value::Int(i64::from(state.watched)),
            int(state.last_played),
            Value::Int(state.play_count.max(0)),
        ])?;
        Ok(())
    }

    fn wait_mark(&mut self, m: &Mark, path_only: bool) -> Result<()> {
        self.stmt(
            "INSERT OR REPLACE INTO waiting_marks (path, path_only, size, kind, which, edition, \
             tmdb, name, year, title, title_year, position_ms, duration_ms, watched, \
             last_played, play_count) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        )?
        .execute(&[
            Value::Blob(&m.path),
            Value::Int(i64::from(path_only)),
            Value::Int(to_i64(m.size)),
            Value::Int(m.sort.code()),
            Value::Text(&m.which),
            text(m.edition.as_deref()),
            int(m.tmdb),
            Value::Text(&m.name.0),
            int(m.name.1),
            text(m.title.as_ref().map(|t| t.0.as_str())),
            int(m.title.as_ref().and_then(|t| t.1)),
            Value::Int(m.state.position_ms.max(0)),
            int(m.state.duration_ms),
            Value::Int(i64::from(m.state.watched)),
            int(m.state.last_played),
            Value::Int(m.state.play_count.max(0)),
        ])?;
        Ok(())
    }

    /// Puts the marks that wait for `file` on it, if any do and it has none of its own (the
    /// module's comment). In the caller's transaction.
    pub(super) fn settle(&mut self, file: FileId) -> Result<()> {
        let any = self
            .stmt("SELECT 1 FROM waiting_marks LIMIT 1")?
            .query_one(&[], |r| r.int(0))?;
        if any.is_none() {
            return Ok(());
        }
        let Some(now) = self
            .stmt(file_marks!("WHERE f.id = ?1"))?
            .query_one(&[Value::Int(file.0)], read_now)?
        else {
            return Ok(());
        };
        let here = &now.mark;
        let at_path = self
            .stmt(waiting_marks!("WHERE path = ?1"))?
            .query_one(&[Value::Blob(&here.path)], read_waiting)?;
        let found = match at_path {
            Some(w) => Some(w),
            None => self
                .stmt(waiting_marks!(
                    "WHERE path_only = 0 AND which = ?1 AND kind = ?2 ORDER BY id"
                ))?
                .query(
                    &[Value::Text(&here.which), Value::Int(here.sort.code())],
                    read_waiting,
                )?
                .into_iter()
                .filter(|w| w.same_title(here))
                .max_by_key(|w| (w.alike(here), w.state.last_played)),
        };
        let Some(waited) = found else {
            return Ok(());
        };
        if !now.own {
            self.put_state(file, &waited.state_for(here))?;
        }
        self.stmt("DELETE FROM waiting_marks WHERE path = ?1")?
            .execute(&[Value::Blob(&waited.path)])?;
        Ok(())
    }

    /// The same for each file of `group`, there or not.
    pub(super) fn settle_group(&mut self, group: i64) -> Result<()> {
        let any = self
            .stmt("SELECT 1 FROM waiting_marks LIMIT 1")?
            .query_one(&[], |r| r.int(0))?;
        if any.is_none() {
            return Ok(());
        }
        let files = self
            .stmt("SELECT file FROM recognised WHERE grp = ?1 ORDER BY file")?
            .query(&[Value::Int(group)], |r| r.int(0).map(FileId))?;
        for file in files {
            self.settle(file)?;
        }
        Ok(())
    }

    /// [`Library::forget_place`], and what the user left there waits for its files to be found
    /// again: their marks, when they were added, what the folder was said to hold. For a
    /// restore of the list of sources, which has no say in those.
    pub fn forget_place_keeping(&mut self, root: &Path) -> Result<usize> {
        let root = normal(root);
        self.transaction(|lib| {
            let places: Vec<_> = lib
                .places()?
                .into_iter()
                .filter(|p| p.root.starts_with(&root))
                .collect();
            let (now, _) = lib.marks_now()?;
            let class = classes(now.iter().map(|n| &n.mark));
            let goes = |n: &Now| {
                let path = Path::new(OsStr::from_bytes(&n.mark.path));
                places.iter().any(|p| path.starts_with(&p.root))
            };
            let stays: HashSet<Class> = now
                .iter()
                .filter(|n| n.there && !goes(n))
                .map(|n| class(&n.mark))
                .collect();
            for n in now.iter().filter(|n| goes(n)) {
                if n.mark.state.marked() {
                    lib.wait_mark(&n.mark, stays.contains(&class(&n.mark)))?;
                }
                let added = lib.first_seen(n.id)?;
                if let Some(at) = added.filter(|_| n.there) {
                    lib.wait_choice(ADDED, &n.mark.path, &at.to_string())?;
                }
            }
            for p in places.iter().filter(|p| p.kind != PlaceKind::Auto) {
                let path = p.root.as_os_str().as_bytes();
                lib.wait_choice(FOLDER, path, &p.kind.code().to_string())?;
            }
            lib.drop_places(&places.iter().map(|p| p.id).collect::<Vec<PlaceId>>())
        })
    }

    // ---- the choices ----

    /// The user's choices, those that wait among them.
    pub fn choices(&mut self) -> Result<Choices> {
        self.transaction(|lib| {
            let mut added: HashMap<Vec<u8>, i64> = HashMap::new();
            let mut folders: HashMap<Vec<u8>, PlaceKind> = HashMap::new();
            let mut titles: HashMap<String, Picked> = HashMap::new();
            let waiting = lib
                .stmt("SELECT what, key, value FROM waiting_choices ORDER BY id")?
                .query(&[], |r| Ok((r.int(0)?, r.blob(1)?, r.text(2)?)))?;
            for (what, key, value) in waiting {
                match (what, value.parse::<i64>()) {
                    (ADDED, Ok(at)) => _ = added.insert(key, at),
                    (FOLDER, Ok(kind)) => _ = folders.insert(key, PlaceKind::from_code(kind)),
                    (PICKED, _) => {
                        if let Some(p) = picked(&String::from_utf8_lossy(&key), &value) {
                            titles.insert(p.key(), p);
                        }
                    }
                    _ => {}
                }
            }
            // what is there says more than what waited for it
            for (root, rel, at) in lib
                .stmt(
                    "SELECT p.root, f.path, f.first_seen FROM files f \
                     JOIN places p ON p.id = f.place WHERE f.missing_since IS NULL",
                )?
                .query(&[], |r| Ok((r.blob(0)?, r.blob(1)?, r.int(2)?)))?
            {
                added.insert(full(Path::new(OsStr::from_bytes(&root)), &rel), at);
            }
            for p in lib.places()? {
                folders.insert(p.root.into_os_string().into_encoded_bytes(), p.kind);
            }
            for p in lib
                .stmt(
                    "SELECT t.kind, t.tmdb, CASE WHEN t.poster_picked = 1 THEN p.path END, \
                     CASE WHEN t.backdrop_picked = 1 THEN b.path END FROM titles t \
                     LEFT JOIN pictures p ON p.id = t.poster \
                     LEFT JOIN pictures b ON b.id = t.backdrop",
                )?
                .query(&[], |r| {
                    Ok(Picked {
                        film: r.int(0)? == TitleKind::Film.code(),
                        tmdb: r.int(1)?,
                        poster: r.opt_text(2)?,
                        backdrop: r.opt_text(3)?,
                    })
                })?
            {
                titles.insert(p.key(), p);
            }
            let mut out = Choices {
                added: added.into_iter().collect(),
                folders: folders.into_iter().collect(),
                titles: titles.into_values().collect(),
            };
            out.added.sort();
            out.folders.sort_by(|a, b| a.0.cmp(&b.0));
            out.titles.sort_by_key(|t| (!t.film, t.tmdb));
            Ok(out)
        })
    }

    /// Puts a backup's choices back, all or none of them: those of a file, a folder or a title
    /// come since stay. `with` is done with them, last: a failure of its own undoes them.
    /// Whether a folder's files are to be recognised again (a scan is due).
    pub fn restore_choices<E: From<super::Error>>(
        &mut self,
        old: &Choices,
        with: impl FnOnce() -> std::result::Result<(), E>,
    ) -> std::result::Result<bool, E> {
        let mut refused = None;
        let done = self.transaction(|lib| {
            let rescan = lib.put_choices(old)?;
            if let Err(e) = with() {
                refused = Some(e);
                return Err(super::Error::Refused {
                    path: PathBuf::new(),
                    why: "what is restored with them failed",
                });
            }
            Ok(rescan)
        });
        match refused {
            Some(e) => Err(e),
            None => Ok(done?),
        }
    }

    fn put_choices(&mut self, old: &Choices) -> Result<bool> {
        let places: Vec<(PathBuf, PlaceId, bool)> = {
            let mut out = Vec::new();
            for p in self.places()? {
                let scanned = self.place_scanned(p.id)?;
                out.push((p.root, p.id, scanned));
            }
            out
        };
        let mut rescan = false;
        for (root, kind) in &old.folders {
            let path = Path::new(OsStr::from_bytes(root));
            self.stmt("DELETE FROM waiting_choices WHERE what = 2 AND key = ?1")?
                .execute(&[Value::Blob(root)])?;
            match places.iter().find(|p| p.0 == path) {
                Some(p) => rescan |= self.say_kind(p.1, *kind)?,
                // `Library::place` makes the folder's row with it
                None if *kind != PlaceKind::Auto => {
                    self.wait_choice(FOLDER, root, &kind.code().to_string())?;
                }
                None => {}
            }
        }
        for (path, at) in &old.added {
            self.stmt("DELETE FROM waiting_choices WHERE what = 1 AND key = ?1")?
                .execute(&[Value::Blob(path)])?;
            let of = Path::new(OsStr::from_bytes(path));
            let (mut found, mut whole) = (0, false);
            for (root, id, scanned) in &places {
                let Ok(rel) = of.strip_prefix(root) else {
                    continue;
                };
                whole |= scanned;
                found += self
                    .stmt(
                        "UPDATE files SET first_seen = ?3 WHERE place = ?1 AND path = ?2 \
                         AND missing_since IS NULL",
                    )?
                    .execute(&[
                        Value::Int(id.0),
                        Value::Blob(rel.as_os_str().as_bytes()),
                        Value::Int(*at),
                    ])?;
            }
            if found == 0 && !whole {
                self.wait_choice(ADDED, path, &at.to_string())?;
            }
        }
        for title in &old.titles {
            let kind = if title.film {
                TitleKind::Film
            } else {
                TitleKind::Show
            };
            self.stmt("DELETE FROM waiting_choices WHERE what = 3 AND key = ?1")?
                .execute(&[Value::Blob(title.key().as_bytes())])?;
            let row = self
                .stmt("SELECT id FROM titles WHERE kind = ?1 AND tmdb = ?2")?
                .query_one(&[Value::Int(kind.code()), Value::Int(title.tmdb)], |r| {
                    r.int(0)
                })?;
            match row {
                Some(id) => self.pick(id, title)?,
                None if title.any() => {
                    let value = [&title.poster, &title.backdrop]
                        .map(|p| p.clone().unwrap_or_default())
                        .join("\n");
                    self.wait_choice(PICKED, title.key().as_bytes(), &value)?;
                }
                None => {}
            }
        }
        Ok(rescan)
    }

    fn wait_choice(&mut self, what: i64, key: &[u8], value: &str) -> Result<()> {
        self.stmt("INSERT OR REPLACE INTO waiting_choices (what, key, value) VALUES (?1, ?2, ?3)")?
            .execute(&[Value::Int(what), Value::Blob(key), Value::Text(value)])?;
        Ok(())
    }

    /// What waits as `what` for `key`, which waits no longer.
    fn take_choice(&mut self, what: i64, key: &[u8]) -> Result<Option<String>> {
        let value = self
            .stmt("SELECT value FROM waiting_choices WHERE what = ?1 AND key = ?2")?
            .query_one(&[Value::Int(what), Value::Blob(key)], |r| r.text(0))?;
        if value.is_some() {
            self.stmt("DELETE FROM waiting_choices WHERE what = ?1 AND key = ?2")?
                .execute(&[Value::Int(what), Value::Blob(key)])?;
        }
        Ok(value)
    }

    /// Title `id`'s artwork is what was picked, and what wasn't is chosen anew (due to be
    /// fetched) if the user picked it since.
    fn pick(&mut self, id: i64, to: &Picked) -> Result<()> {
        let size = self.backdrop_size()?;
        let mut undone = 0;
        for (path, size, set, unset) in [
            (
                &to.poster,
                POSTER,
                "UPDATE titles SET poster = ?2, poster_picked = 1 WHERE id = ?1",
                "UPDATE titles SET poster_picked = 0 WHERE id = ?1 AND poster_picked != 0",
            ),
            (
                &to.backdrop,
                size.as_str(),
                "UPDATE titles SET backdrop = ?2, backdrop_picked = 1 WHERE id = ?1",
                "UPDATE titles SET backdrop_picked = 0 WHERE id = ?1 AND backdrop_picked != 0",
            ),
        ] {
            // a path the image server wouldn't be asked for is none
            let row = match path.as_ref().filter(|p| api::picture(size, p).is_some()) {
                Some(path) => self.picture_at(path, size)?,
                None => None,
            };
            match row {
                Some(p) => {
                    self.stmt(set)?
                        .execute(&[Value::Int(id), Value::Int(p.0)])?;
                }
                None => undone += self.stmt(unset)?.execute(&[Value::Int(id)])?,
            }
        }
        if undone > 0 {
            self.stmt("UPDATE titles SET fetched = 0 WHERE id = ?1")?
                .execute(&[Value::Int(id)])?;
            self.stmt("UPDATE groups SET tried = NULL WHERE state = ?2 AND title = ?1")?
                .execute(&[Value::Int(id), Value::Int(MatchCode::Matched.code())])?;
        }
        Ok(())
    }

    /// The artwork that waits for the title `id`, fetched now, put on it.
    pub(super) fn settle_picked(&mut self, id: i64, kind: TitleKind, tmdb: i64) -> Result<()> {
        let key = format!("{} {tmdb}", kind.code());
        match self.take_choice(PICKED, key.as_bytes())? {
            Some(value) => match picked(&key, &value) {
                Some(p) => self.pick(id, &p),
                None => Ok(()),
            },
            None => Ok(()),
        }
    }

    /// When the file at `rel` in `place`, new to the library, was added: what waits for its
    /// path, else `at`.
    pub(super) fn settle_added(&mut self, place: PlaceId, rel: &[u8], at: i64) -> Result<i64> {
        let any = self
            .stmt("SELECT 1 FROM waiting_choices WHERE what = 1 LIMIT 1")?
            .query_one(&[], |r| r.int(0))?;
        if any.is_none() {
            return Ok(at);
        }
        let root = self
            .stmt("SELECT root FROM places WHERE id = ?1")?
            .query_one(&[Value::Int(place.0)], |r| r.blob(0))?
            .unwrap_or_default();
        let path = full(Path::new(OsStr::from_bytes(&root)), rel);
        let waited = self.take_choice(ADDED, &path)?;
        Ok(waited.and_then(|v| v.parse().ok()).unwrap_or(at))
    }

    /// `place` is scanned whole: the dates that still wait for a file in it are of files that
    /// are gone.
    pub(super) fn drop_waiting_dates(&mut self, place: PlaceId) -> Result<()> {
        let Some(root) = self
            .stmt("SELECT root FROM places WHERE id = ?1")?
            .query_one(&[Value::Int(place.0)], |r| r.blob(0))?
        else {
            return Ok(());
        };
        let waiting = self
            .stmt("SELECT key FROM waiting_choices WHERE what = 1")?
            .query(&[], |r| r.blob(0))?;
        let root = Path::new(OsStr::from_bytes(&root));
        for path in waiting {
            if Path::new(OsStr::from_bytes(&path)).starts_with(root) {
                self.stmt("DELETE FROM waiting_choices WHERE what = 1 AND key = ?1")?
                    .execute(&[Value::Blob(&path)])?;
            }
        }
        Ok(())
    }
}

/// The artwork `value` says was picked for the title `key`.
fn picked(key: &str, value: &str) -> Option<Picked> {
    let (kind, tmdb) = key.split_once(' ')?;
    let (poster, backdrop) = value.split_once('\n')?;
    let path = |p: &str| (!p.is_empty()).then(|| p.to_string());
    Some(Picked {
        film: kind == "1",
        tmdb: tmdb.parse().ok()?,
        poster: path(poster),
        backdrop: path(backdrop),
    })
}

#[cfg(test)]
mod tests;
