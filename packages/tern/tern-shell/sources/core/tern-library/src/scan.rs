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
//! A place's first scan (the store knew none of its files) dates each file it finds by its
//! modified time (or now, if that is later), so "recently added" starts in the order the
//! files came to the place; later scans date new files by the scan's time.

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
}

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
pub fn walk(src: &mut dyn Source, root: &Path, cancel: &AtomicBool) -> Result<Walk, ListError> {
    let mut walk = Walk {
        complete: true,
        ..Walk::default()
    };
    // (folder below the place, the depth of the folders in it)
    let mut todo: Vec<(Vec<u8>, usize)> = vec![(Vec::new(), 0)];
    while let Some((rel, depth)) = todo.pop() {
        if cancel.load(Ordering::Relaxed) {
            walk.cancelled = true;
            return Ok(walk);
        }
        let listed = match src.list(&full_path(root, &rel)) {
            Ok(l) => l,
            Err(e) if rel.is_empty() => return Err(e),
            Err(_) => {
                walk.incomplete.push(rel);
                continue;
            }
        };
        walk.folders += 1;
        if listed.truncated {
            walk.incomplete.push(rel.clone());
        }
        let mut dirs = Vec::new();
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
                if walk.files.len() >= MAX_FILES {
                    walk.complete = false;
                    return Ok(walk);
                }
                let stat = src.stat(&full_path(root, &child)).ok();
                walk.files.push(Seen { rel: child, stat });
            }
        }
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
    let mut taken: HashSet<FileId> = HashSet::new();
    if walk.complete {
        let mut by_stat: HashMap<(u64, i64), Vec<&KnownFile>> = HashMap::new();
        for k in &gone {
            by_stat.entry((k.size, k.mtime_ns)).or_default().push(k);
        }
        for (rel, st) in fresh {
            let free: Vec<&KnownFile> = by_stat
                .get(&(st.size, st.mtime_ns))
                .map(|c| {
                    c.iter()
                        .copied()
                        .filter(|k| !taken.contains(&k.id))
                        .collect()
                })
                .unwrap_or_default();
            let pick = match free.as_slice() {
                [one] => Some(*one),
                [] => None,
                several => {
                    let same: Vec<&&KnownFile> = several
                        .iter()
                        .filter(|k| file_name(&k.rel) == file_name(rel))
                        .collect();
                    match same.as_slice() {
                        [one] => Some(**one),
                        _ => None,
                    }
                }
            };
            match pick {
                Some(k) => {
                    taken.insert(k.id);
                    plan.moved.push((k.id, rel.to_vec(), st));
                }
                None => plan.new.push((rel.to_vec(), st)),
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

fn recognised(rel: &[u8], kind: PlaceKind) -> recognise::Recognised {
    recognise::recognise(&String::from_utf8_lossy(rel), kind)
}

/// Writes `plan` for `place` at `now` (s), in batches (the module's top comment).
/// `first_scan`: the store knew none of the place's files.
pub fn apply(
    lib: &mut Library,
    place: PlaceId,
    plan: &Plan,
    now: i64,
    first_scan: bool,
    cancel: &AtomicBool,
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
    for batch in ops.chunks(BATCH) {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        let mut counts = Report::default();
        lib.transaction(|lib| {
            for op in batch {
                match *op {
                    Op::Changed(id, rel, st) => {
                        lib.update_file(id, st.size, st.mtime_ns)?;
                        lib.put_recognised(id, &recognised(rel, kind))?;
                        counts.changed += 1;
                    }
                    Op::Back(id) => {
                        lib.update_back(id)?;
                        counts.back += 1;
                    }
                    Op::Moved(id, rel, st) => {
                        lib.move_file(id, rel, st.size, st.mtime_ns)?;
                        lib.put_recognised(id, &recognised(rel, kind))?;
                        counts.moved += 1;
                    }
                    Op::Rerecognise(id, rel) => {
                        lib.put_recognised(id, &recognised(rel, kind))?;
                        counts.rerecognised += 1;
                    }
                    Op::New(rel, st) => {
                        let dated = if first_scan {
                            st.mtime_ns.div_euclid(1_000_000_000).min(now)
                        } else {
                            now
                        };
                        let id = lib.add_file(place, rel, st.size, st.mtime_ns, dated)?;
                        lib.put_recognised(id, &recognised(rel, kind))?;
                        counts.new += 1;
                    }
                    Op::Missing(id) => {
                        lib.set_missing(id, now)?;
                        counts.missing += 1;
                    }
                }
            }
            Ok(())
        })?;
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
/// [`apply`]. The place is added to the store at its first scan that can list it.
pub fn scan(
    lib: &mut Library,
    src: &mut dyn Source,
    root: &Path,
    now: i64,
    cancel: &AtomicBool,
) -> Result<Report, ScanError> {
    let walked = walk(src, root, cancel).map_err(ScanError::Offline)?;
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
    let place = lib.place(root)?;
    let known = lib.known_files(place)?;
    let planned = plan(&known, &walked);
    let done = apply(lib, place, &planned, now, known.is_empty(), cancel)?;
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
mod tests;
