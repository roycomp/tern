// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The scanner: a place walked, compared with the store, the differences written.
//!
//! 1. [`walk`]: the place's folders listed through a [`Source`]; the program's is
//!    [`ReadOnly`], the core's read-only listing (`tern_core::browse::list_in`, which reads
//!    through `tern_core::readonly`) and `readonly::metadata` for each video's size and
//!    modified time. Video files only (the listing's notion: `browse::is_video`), hidden
//!    entries and extras left out (`recognise::is_excluded_dir`, `is_excluded_file`), at
//!    most [`MAX_DEPTH`] folders down and [`MAX_FILES`] files. Nothing is written anywhere,
//!    and nothing is opened but folders. A folder that can't be listed (or was cut short) is
//!    noted; the place's own root failing is [`ScanError::Offline`], and nothing changes.
//!    Cancellable between folders: a cancelled walk changes nothing.
//! 2. [`plan`]: the walk against the files the store knows, a pure function: unchanged (no
//!    write at all), changed (size or time), back (missing, seen again), moved (a path that
//!    went and a new one with the same size and modified time, the same name deciding
//!    between several; a rename keeps the time), new, and missing (known, not seen, and not
//!    below a folder that couldn't be listed). With a walk cut short by [`MAX_FILES`] nothing
//!    is marked missing or moved.
//! 3. [`apply`]: the plan written in batches of [`BATCH`] changes, each batch one
//!    transaction; new, changed and moved files (and those recognised by older rules) are
//!    recognised again. Cancellable between batches: what is written is whole, the rest waits
//!    for the next scan.
//!
//! A place's first scan (until one has gone through whole: the place's `scanned` mark) dates
//! each file it finds by its modified time (or now, if that is later), so "recently added"
//! starts in the order the files came to the place; later scans date new files by the scan's
//! time.
//!
//! A folder alone ([`scan_folder`]: one a Radarr or Sonarr says it changed, ADR-0016) is
//! walked, planned against the store's files below it only, and written the same way, with
//! the ids the instance gave ([`Hint`]) put on the recognition of a file whose name gave
//! none; the place's `scanned` mark and kind are left as they are.
//!
//! A folder reached twice (a link back up the tree) is listed once, by its identity
//! ([`Source::identity`]); one listed only in part (`Listed::partial`: a read error part of
//! the way) counts as incomplete. A video with `sample` as a word in its name is a sample, and
//! kept out, only when it is under 5 % of the largest video in its folder ([`SAMPLE_SHARE`];
//! a folder named `Sample` is kept out whole), so "The Sample Collector (2010)" stays.

use std::collections::{HashMap, HashSet};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use tern_core::browse::{self, ListError, Listing};
use tern_core::readonly;

use crate::recognise::{self, PlaceKind};
use crate::store::{self, FileId, KnownFile, Library, PlaceId};

/// The deepest folder entered, counting the place's own folders as 0.
pub const MAX_DEPTH: usize = 12;
/// The most files one scan of a place takes.
pub const MAX_FILES: usize = 200_000;
/// Changes per transaction.
pub const BATCH: usize = 500;

/// A file's size and modified time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Stat {
    pub size: u64,
    pub mtime_ns: i64,
}

/// Where the scanner lists folders and asks a file's size and time.
pub trait Source {
    /// The folder's folders and video files ([`browse::Listing`]).
    fn list(&mut self, dir: &Path) -> Listing;
    fn stat(&mut self, file: &Path) -> io::Result<Stat>;
    /// The folder's identity on its file system (device, inode), so a folder reached a second
    /// time (a link back up the tree, `all -> .`) is listed once; none when it can't be told
    /// (then it is listed as found).
    fn identity(&mut self, _dir: &Path) -> Option<(u64, u64)> {
        None
    }
}

/// What a scan answers to as it goes: whether to stop, a pause between steps, and how far it
/// got. The program's steps back while a file plays (`step` waits); a plain `AtomicBool` only
/// cancels.
pub trait Control {
    /// Stop at the next step: between folders, between batches. Asked again inside each
    /// write transaction (the place's own, each batch's) before anything is written: once it
    /// says yes, nothing more of the scan is written (the program's place removed meanwhile).
    fn cancelled(&self) -> bool;
    /// Called before each folder and each batch; may wait.
    fn step(&self) {}
    /// Folders listed and files found so far, after each folder.
    fn walked(&self, _folders: usize, _files: usize) {}
}

impl Control for AtomicBool {
    fn cancelled(&self) -> bool {
        self.load(Ordering::Relaxed)
    }
}

/// A file smaller than this share of the largest video beside it, with `sample` as a word in
/// its name, is a sample (1 in 20: 5 %).
pub const SAMPLE_SHARE: u64 = 20;

/// The file system, read-only, through the core's listing.
pub struct ReadOnly {
    shares: PathBuf,
}

impl ReadOnly {
    /// With the box's shares' folder (`/storage/network`).
    pub fn new() -> ReadOnly {
        ReadOnly::with_shares(Path::new(browse::NETWORK_SHARE))
    }

    /// With `shares` as the shares' folder (tests).
    pub fn with_shares(shares: &Path) -> ReadOnly {
        ReadOnly {
            shares: shares.to_path_buf(),
        }
    }
}

impl Default for ReadOnly {
    fn default() -> Self {
        ReadOnly::new()
    }
}

impl Source for ReadOnly {
    fn list(&mut self, dir: &Path) -> Listing {
        browse::list_in(dir, &self.shares)
    }

    fn identity(&mut self, dir: &Path) -> Option<(u64, u64)> {
        readonly::metadata(dir).ok().map(|m| (m.dev(), m.ino()))
    }

    fn stat(&mut self, file: &Path) -> io::Result<Stat> {
        let m = readonly::metadata(file)?;
        if !m.is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a file"));
        }
        let ns = m
            .mtime()
            .saturating_mul(1_000_000_000)
            .saturating_add(m.mtime_nsec());
        Ok(Stat {
            size: m.len(),
            mtime_ns: ns,
        })
    }
}

/// A file the walk saw: its path below the place (bytes), and its size and time if `stat`
/// answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub rel: Vec<u8>,
    pub stat: Option<Stat>,
}

/// What a walk found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Walk {
    pub files: Vec<Seen>,
    /// Folders listed.
    pub folders: usize,
    /// Folders below the place not (fully) listed: a failed listing, one cut at the listing's
    /// cap, one past [`MAX_DEPTH`]. Nothing below them is marked missing.
    pub incomplete: Vec<Vec<u8>>,
    /// Every folder was reached ([`MAX_FILES`] not hit).
    pub complete: bool,
    pub cancelled: bool,
}

fn join_rel(dir: &[u8], name: &[u8]) -> Vec<u8> {
    let mut out = dir.to_vec();
    if !out.is_empty() {
        out.push(b'/');
    }
    out.extend_from_slice(name);
    out
}

fn full_path(root: &Path, rel: &[u8]) -> PathBuf {
    if rel.is_empty() {
        root.to_path_buf()
    } else {
        root.join(std::ffi::OsStr::from_bytes(rel))
    }
}

/// Walks the place at `root` (see the module's top comment).
pub fn walk(src: &mut dyn Source, root: &Path, ctl: &dyn Control) -> Result<Walk, ListError> {
    walk_below(src, root, &[], ctl)
}

/// Walks the place at `root` from its folder `start` down (empty: the whole place); the
/// paths found are the place's. `start` failing to list is the error.
pub fn walk_below(
    src: &mut dyn Source,
    root: &Path,
    start: &[u8],
    ctl: &dyn Control,
) -> Result<Walk, ListError> {
    let mut walk = Walk {
        complete: true,
        ..Walk::default()
    };
    let start_depth = if start.is_empty() {
        0
    } else {
        start.iter().filter(|&&b| b == b'/').count() + 1
    };
    // the folders listed, by identity: one reached again through a link is not listed twice
    let mut listed_ids: HashSet<(u64, u64)> = HashSet::new();
    // (folder below the place, the depth of the folders in it)
    let mut todo: Vec<(Vec<u8>, usize)> = vec![(start.to_vec(), start_depth)];
    while let Some((rel, depth)) = todo.pop() {
        ctl.step();
        if ctl.cancelled() {
            walk.cancelled = true;
            return Ok(walk);
        }
        let dir = full_path(root, &rel);
        let listed = match src.list(&dir) {
            Ok(l) => l,
            Err(e) if rel == start => return Err(e),
            Err(_) => {
                walk.incomplete.push(rel);
                continue;
            }
        };
        if let Some(id) = src.identity(&dir)
            && !listed_ids.insert(id)
        {
            // listed already under another path: its files are there
            continue;
        }
        walk.folders += 1;
        if listed.truncated || listed.partial {
            walk.incomplete.push(rel.clone());
        }
        let mut dirs = Vec::new();
        // this folder's videos, with their size and time: a sample is told by its size
        // against the largest beside it
        let mut videos: Vec<(Vec<u8>, bool, Option<Stat>)> = Vec::new();
        for e in listed.entries {
            let child = join_rel(&rel, e.file_name.as_bytes());
            if e.is_dir {
                if recognise::is_excluded_dir(&e.name, depth) {
                    continue;
                }
                if depth + 1 > MAX_DEPTH {
                    walk.incomplete.push(child);
                } else {
                    dirs.push((child, depth + 1));
                }
            } else if browse::is_video(&e.name) && !recognise::is_excluded_file(&e.name) {
                if walk.files.len() + videos.len() >= MAX_FILES {
                    walk.complete = false;
                    break;
                }
                let stat = src.stat(&full_path(root, &child)).ok();
                videos.push((child, recognise::has_sample_word(&e.name), stat));
            }
        }
        let largest = videos
            .iter()
            .filter_map(|(_, _, st)| st.map(|s| s.size))
            .max()
            .unwrap_or(0);
        for (rel, sample_word, stat) in videos {
            let small = stat.is_some_and(|s| s.size.saturating_mul(SAMPLE_SHARE) < largest);
            if sample_word && small {
                continue;
            }
            walk.files.push(Seen { rel, stat });
        }
        if !walk.complete {
            return Ok(walk);
        }
        ctl.walked(walk.folders, walk.files.len());
        // in the listing's order: the first folder on top
        todo.extend(dirs.into_iter().rev());
    }
    Ok(walk)
}

/// What a scan changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Seen with another size or time (and there again, if it was missing).
    pub changed: Vec<(FileId, Vec<u8>, Stat)>,
    /// Missing, seen again unchanged.
    pub back: Vec<FileId>,
    /// At a new path in the place.
    pub moved: Vec<(FileId, Vec<u8>, Stat)>,
    /// Unchanged, recognised by older rules (or not at all).
    pub rerecognise: Vec<(FileId, Vec<u8>)>,
    pub new: Vec<(Vec<u8>, Stat)>,
    /// Known, there before, not seen now.
    pub missing: Vec<FileId>,
    /// Seen as the store has it: nothing to write.
    pub unchanged: usize,
}

/// Whether `rel` is below the folder `dir` (the place's own folder, empty, has everything).
fn below(rel: &[u8], dir: &[u8]) -> bool {
    dir.is_empty() || (rel.starts_with(dir) && rel.get(dir.len()) == Some(&b'/'))
}

fn file_name(rel: &[u8]) -> &[u8] {
    rel.rsplit(|&b| b == b'/').next().unwrap_or(rel)
}

/// Compares the walk with the files the store knows (the module's top comment).
pub fn plan(known: &[KnownFile], walk: &Walk) -> Plan {
    let mut plan = Plan::default();
    let by_path: HashMap<&[u8], &KnownFile> = known.iter().map(|k| (k.rel.as_slice(), k)).collect();
    let outdated = |k: &KnownFile| k.rules != Some(recognise::RULES);
    let mut seen: HashSet<&[u8]> = HashSet::new();
    let mut fresh: Vec<(&[u8], Stat)> = Vec::new();
    for s in &walk.files {
        seen.insert(&s.rel);
        match (by_path.get(s.rel.as_slice()), s.stat) {
            // stat failed: as the store has it
            (Some(_), None) => plan.unchanged += 1,
            (None, None) => {}
            (Some(k), Some(st)) if (k.size, k.mtime_ns) != (st.size, st.mtime_ns) => {
                plan.changed.push((k.id, s.rel.clone(), st));
            }
            (Some(k), Some(_)) => {
                if k.missing {
                    plan.back.push(k.id);
                } else if !outdated(k) {
                    plan.unchanged += 1;
                }
                if outdated(k) {
                    plan.rerecognise.push((k.id, s.rel.clone()));
                }
            }
            (None, Some(st)) => fresh.push((&s.rel, st)),
        }
    }
    let protected = |rel: &[u8]| walk.incomplete.iter().any(|d| below(rel, d));
    // known, not seen, and not where the walk couldn't look: gone from where they were
    let gone: Vec<&KnownFile> = known
        .iter()
        .filter(|k| !seen.contains(k.rel.as_slice()) && !protected(&k.rel))
        .collect();
    if walk.complete {
        let mut gone_by_stat: HashMap<(u64, i64), Vec<&KnownFile>> = HashMap::new();
        for k in &gone {
            gone_by_stat
                .entry((k.size, k.mtime_ns))
                .or_default()
                .push(k);
        }
        let mut fresh_by_stat: HashMap<(u64, i64), Vec<&[u8]>> = HashMap::new();
        let mut order: Vec<(u64, i64)> = Vec::new();
        for (rel, st) in &fresh {
            let key = (st.size, st.mtime_ns);
            let group = fresh_by_stat.entry(key).or_default();
            if group.is_empty() {
                order.push(key);
            }
            group.push(rel);
        }
        let mut taken: HashSet<FileId> = HashSet::new();
        for key in order {
            let paths = fresh_by_stat.remove(&key).unwrap_or_default();
            let rows = gone_by_stat.get(&key).cloned().unwrap_or_default();
            let st = Stat {
                size: key.0,
                mtime_ns: key.1,
            };
            for (rel, row) in pair_moves(&rows, &paths) {
                match row {
                    Some(k) => {
                        taken.insert(k.id);
                        plan.moved.push((k.id, rel.to_vec(), st));
                    }
                    None => plan.new.push((rel.to_vec(), st)),
                }
            }
        }
        plan.missing = gone
            .iter()
            .filter(|k| !k.missing && !taken.contains(&k.id))
            .map(|k| k.id)
            .collect();
    } else {
        plan.new = fresh.into_iter().map(|(r, s)| (r.to_vec(), s)).collect();
    }
    plan
}

/// Pairs the new paths with the rows gone that have the same size and modified time, the same
/// either way round: a path and a row whose file names match each other only, first; then,
/// if exactly one of each is left, those two (a rename); every other path is new. Several
/// paths for one row, or several rows for one path, with nothing to tell them apart, are
/// all new: a guess would give one file another's state.
fn pair_moves<'k, 'p>(
    rows: &[&'k KnownFile],
    paths: &[&'p [u8]],
) -> Vec<(&'p [u8], Option<&'k KnownFile>)> {
    let mut row_used = vec![false; rows.len()];
    let mut out: Vec<(&'p [u8], Option<&'k KnownFile>)> = Vec::new();
    let mut left: Vec<&'p [u8]> = Vec::new();
    for &p in paths {
        let name = file_name(p);
        let same: Vec<usize> = (0..rows.len())
            .filter(|&i| !row_used[i] && file_name(&rows[i].rel) == name)
            .collect();
        let rivals = paths.iter().filter(|q| file_name(q) == name).count();
        match same.as_slice() {
            [i] if rivals == 1 => {
                row_used[*i] = true;
                out.push((p, Some(rows[*i])));
            }
            _ => left.push(p),
        }
    }
    let free: Vec<usize> = (0..rows.len()).filter(|&i| !row_used[i]).collect();
    match (left.as_slice(), free.as_slice()) {
        ([p], [i]) => out.push((p, Some(rows[*i]))),
        _ => out.extend(left.into_iter().map(|p| (p, None))),
    }
    out
}

/// What a scan did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub folders: usize,
    pub files: usize,
    pub new: usize,
    pub changed: usize,
    pub moved: usize,
    pub back: usize,
    pub missing: usize,
    pub rerecognised: usize,
    pub unchanged: usize,
    /// Folders not (fully) listed.
    pub incomplete: usize,
    /// The walk reached every folder.
    pub complete: bool,
    /// Stopped before the end: what is written is whole; the rest waits for the next scan.
    pub cancelled: bool,
}

/// Why a scan stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanError {
    /// The place's own folder couldn't be listed (a share offline, a drive gone): nothing
    /// changed.
    Offline(ListError),
    Store(store::Error),
}

impl From<store::Error> for ScanError {
    fn from(e: store::Error) -> ScanError {
        ScanError::Store(e)
    }
}

enum Op<'p> {
    Changed(FileId, &'p [u8], Stat),
    Back(FileId),
    Moved(FileId, &'p [u8], Stat),
    Rerecognise(FileId, &'p [u8]),
    New(&'p [u8], Stat),
    Missing(FileId),
}

fn recognised(rel: &[u8], kind: PlaceKind, hint: Option<&Hint>) -> recognise::Recognised {
    let what = recognise::recognise(&String::from_utf8_lossy(rel), kind);
    match hint {
        Some(h) => h.on(what),
        None => what,
    }
}

/// `id` recognised from `rel` with `hint`'s ids (kept for it), else those kept for it.
pub(crate) fn put_hinted(
    lib: &mut Library,
    id: FileId,
    rel: &[u8],
    kind: PlaceKind,
    hint: Option<&Hint>,
) -> Result<(), store::Error> {
    let kept = match hint {
        Some(h) => {
            lib.put_hint(id, h.film, h.tmdb, h.tvdb)?;
            Some(h.clone())
        }
        None => lib
            .hint_of(id)?
            .map(|(film, tmdb, tvdb)| Hint { film, tmdb, tvdb }),
    };
    lib.put_recognised(id, &recognised(rel, kind, kept.as_ref()))
}

/// The ids a Radarr or Sonarr gave for the files of a folder it named (ADR-0016): its film's
/// TMDB id, or its show's TMDB and TVDB ids.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Hint {
    /// A film's (Radarr's), else a show's (Sonarr's).
    pub film: bool,
    pub tmdb: Option<u32>,
    pub tvdb: Option<u32>,
}

impl std::fmt::Debug for Hint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Hint {{ film: {} }}", self.film)
    }
}

impl Hint {
    /// `what` with the hint's ids, when it is of the hint's kind and its name gave no id
    /// that names its title (a film's TMDB or IMDb id; a show's TMDB id or IMDb id).
    pub fn on(&self, what: recognise::Recognised) -> recognise::Recognised {
        use recognise::Recognised;
        match what {
            Recognised::Film(mut f)
                if self.film && f.ids.tmdb.is_none() && f.ids.imdb.is_none() =>
            {
                f.ids.tmdb = self.tmdb;
                Recognised::Film(f)
            }
            Recognised::Episode(mut e)
                if !self.film && e.ids.tmdb.is_none() && e.ids.imdb.is_none() =>
            {
                e.ids.tmdb = self.tmdb;
                e.ids.tvdb = e.ids.tvdb.or(self.tvdb);
                Recognised::Episode(e)
            }
            other => other,
        }
    }
}

/// Writes `plan` for `place` at `now` (s), in batches (the module's top comment).
/// `first_scan`: the store knew none of the place's files.
pub fn apply(
    lib: &mut Library,
    place: PlaceId,
    plan: &Plan,
    now: i64,
    first_scan: bool,
    ctl: &dyn Control,
) -> Result<Report, store::Error> {
    apply_hinted(lib, place, plan, now, first_scan, ctl, None)
}

/// [`apply`], the files recognised with `hint`'s ids.
fn apply_hinted(
    lib: &mut Library,
    place: PlaceId,
    plan: &Plan,
    now: i64,
    first_scan: bool,
    ctl: &dyn Control,
    hint: Option<&Hint>,
) -> Result<Report, store::Error> {
    let kind = lib.place_kind(place)?;
    let mut ops: Vec<Op<'_>> = Vec::new();
    ops.extend(
        plan.changed
            .iter()
            .map(|(id, r, s)| Op::Changed(*id, r, *s)),
    );
    ops.extend(plan.back.iter().map(|id| Op::Back(*id)));
    ops.extend(plan.moved.iter().map(|(id, r, s)| Op::Moved(*id, r, *s)));
    ops.extend(
        plan.rerecognise
            .iter()
            .map(|(id, r)| Op::Rerecognise(*id, r)),
    );
    ops.extend(plan.new.iter().map(|(r, s)| Op::New(r, *s)));
    ops.extend(plan.missing.iter().map(|id| Op::Missing(*id)));
    let mut report = Report {
        unchanged: plan.unchanged,
        ..Report::default()
    };
    // where the walk found files the plan didn't know: a row there now was added (or moved
    // there) meanwhile, by a file played from the browser (`Library::adopt`)
    let found: HashSet<&[u8]> = plan
        .new
        .iter()
        .map(|(r, _)| r.as_slice())
        .chain(plan.moved.iter().map(|(_, r, _)| r.as_slice()))
        .collect();
    for batch in ops.chunks(BATCH) {
        ctl.step();
        if ctl.cancelled() {
            report.cancelled = true;
            break;
        }
        let mut counts = Report::default();
        let written = lib.transaction(|lib| {
            // asked again with the write lock held: a removal of the place that comes after
            // this is a later transaction, and takes what this one writes
            if ctl.cancelled() {
                return Ok(false);
            }
            for op in batch {
                match *op {
                    Op::Changed(id, rel, st) => {
                        lib.update_file(id, st.size, st.mtime_ns)?;
                        put_hinted(lib, id, rel, kind, hint)?;
                        counts.changed += 1;
                    }
                    Op::Back(id) => {
                        lib.update_back(id)?;
                        counts.back += 1;
                    }
                    Op::Moved(id, rel, st) => match lib.file_in(place, rel)? {
                        // adopted meanwhile as a new row: that row is the file now, and
                        // the old one's file is gone
                        Some(there) if there != id => {
                            lib.update_file(there, st.size, st.mtime_ns)?;
                            put_hinted(lib, there, rel, kind, hint)?;
                            lib.set_missing(id, now)?;
                            counts.changed += 1;
                        }
                        Some(_) | None => {
                            lib.move_file(id, rel, st.size, st.mtime_ns)?;
                            put_hinted(lib, id, rel, kind, hint)?;
                            counts.moved += 1;
                        }
                    },
                    Op::Rerecognise(id, rel) => {
                        put_hinted(lib, id, rel, kind, hint)?;
                        counts.rerecognised += 1;
                    }
                    Op::New(rel, st) => {
                        // adopted meanwhile: that row is the file
                        if let Some(there) = lib.file_in(place, rel)? {
                            lib.update_file(there, st.size, st.mtime_ns)?;
                            put_hinted(lib, there, rel, kind, hint)?;
                            counts.changed += 1;
                            continue;
                        }
                        let dated = if first_scan {
                            st.mtime_ns.div_euclid(1_000_000_000).min(now)
                        } else {
                            now
                        };
                        let id = lib.add_file(place, rel, st.size, st.mtime_ns, dated)?;
                        put_hinted(lib, id, rel, kind, hint)?;
                        counts.new += 1;
                    }
                    Op::Missing(id) => {
                        // moved meanwhile to where the walk found a file: there
                        if let Some(path) = lib.path_in_place(id)?
                            && found.contains(path.as_slice())
                        {
                            continue;
                        }
                        // added since this scan began (an import an instance told, scanned
                        // on its own thread): the walk may have passed its folder before it
                        if lib.first_seen(id)?.is_some_and(|t| t >= now) {
                            continue;
                        }
                        lib.set_missing(id, now)?;
                        counts.missing += 1;
                    }
                }
            }
            Ok(true)
        })?;
        if !written {
            report.cancelled = true;
            break;
        }
        report.changed += counts.changed;
        report.back += counts.back;
        report.moved += counts.moved;
        report.rerecognised += counts.rerecognised;
        report.new += counts.new;
        report.missing += counts.missing;
    }
    Ok(report)
}

/// Scans the place at `root` into `lib` at `now` (s since the epoch): [`walk`], [`plan`],
/// [`apply`]. The place is added to the store at its first scan that can list it. A place's
/// first scan is until one has gone through whole (not cancelled, not cut at [`MAX_FILES`]):
/// until then new files are dated by their own times, so an initial import stopped half way
/// doesn't date the rest "now" at the next scan. After a whole scan the place's kind is
/// counted again from what it holds ([`Library::detect_kind`]).
pub fn scan(
    lib: &mut Library,
    src: &mut dyn Source,
    root: &Path,
    now: i64,
    ctl: &dyn Control,
) -> Result<Report, ScanError> {
    let walked = walk(src, root, ctl).map_err(ScanError::Offline)?;
    let mut head = Report {
        folders: walked.folders,
        files: walked.files.len(),
        incomplete: walked.incomplete.len(),
        complete: walked.complete,
        cancelled: walked.cancelled,
        ..Report::default()
    };
    if walked.cancelled {
        return Ok(head);
    }
    // the place made (at its first scan) only if the scan still goes on, the lock held
    let Some(place) = lib.transaction(|lib| {
        if ctl.cancelled() {
            return Ok(None);
        }
        lib.place(root).map(Some)
    })?
    else {
        head.cancelled = true;
        return Ok(head);
    };
    let known = lib.known_files(place)?;
    let planned = plan(&known, &walked);
    let first_scan = !lib.place_scanned(place)?;
    let done = apply(lib, place, &planned, now, first_scan, ctl)?;
    if !done.cancelled && walked.complete {
        lib.mark_scanned(place)?;
        lib.detect_kind(place)?;
    }
    head.new = done.new;
    head.changed = done.changed;
    head.moved = done.moved;
    head.back = done.back;
    head.missing = done.missing;
    head.rerecognised = done.rerecognised;
    head.unchanged = done.unchanged;
    head.cancelled = done.cancelled;
    Ok(head)
}

/// Scans the folder `folder` of the place at `root` alone (the module's top comment): its
/// files planned against the store's below it, written with `hint`'s ids. The place is
/// added to the store if new (its first whole scan still to come). The folder failing to
/// list is [`ScanError::Offline`], and nothing changes.
pub fn scan_folder(
    lib: &mut Library,
    src: &mut dyn Source,
    root: &Path,
    folder: &[u8],
    now: i64,
    ctl: &dyn Control,
    hint: Option<&Hint>,
) -> Result<Report, ScanError> {
    let walked = walk_below(src, root, folder, ctl).map_err(ScanError::Offline)?;
    let mut head = Report {
        folders: walked.folders,
        files: walked.files.len(),
        incomplete: walked.incomplete.len(),
        complete: walked.complete,
        cancelled: walked.cancelled,
        ..Report::default()
    };
    if walked.cancelled {
        return Ok(head);
    }
    let Some(place) = lib.transaction(|lib| {
        if ctl.cancelled() {
            return Ok(None);
        }
        lib.place(root).map(Some)
    })?
    else {
        head.cancelled = true;
        return Ok(head);
    };
    let known: Vec<KnownFile> = lib
        .known_files(place)?
        .into_iter()
        .filter(|k| below(&k.rel, folder))
        .collect();
    let planned = plan(&known, &walked);
    let first_scan = !lib.place_scanned(place)?;
    let done = apply_hinted(lib, place, &planned, now, first_scan, ctl, hint)?;
    head.new = done.new;
    head.changed = done.changed;
    head.moved = done.moved;
    head.back = done.back;
    head.missing = done.missing;
    head.rerecognised = done.rerecognised;
    head.unchanged = done.unchanged;
    head.cancelled = done.cancelled;
    Ok(head)
}

#[cfg(test)]
pub(crate) mod tests;
