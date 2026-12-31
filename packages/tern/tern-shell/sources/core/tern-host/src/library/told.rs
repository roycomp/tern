// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What Radarr and Sonarr tell, carried out on the scanner's thread
//! (docs/decisions/0016-radarr-and-sonarr-tell-tern.md, "What an event does"): the scanner
//! is the one that writes the files' rows, so a folder scanned for an event never races a
//! round over its place. The events come from the requests' thread's catch-up (`arr`) now,
//! and from the webhook's listener later, through one bounded queue ([`TOLD_QUEUE`]): each
//! waits [`ArrTiming::debounce`] first, so that what an instance says in a burst (an
//! upgrade's deletion, then its import) is done together.
//!
//! - **An import** (and a rename's new path): the file found on the box ([`Teller::locate`]:
//!   the instance's mapping, learnt by `tern_library::arr::paths::learn` and checked again
//!   each time by the file's `stat`), its folder scanned alone (`scan::scan_folder`) with the
//!   instance's ids. A file the share doesn't show yet is looked for again after each of
//!   [`ArrTiming::retry`], then left to the daily scan.
//! - **An upgrade or a rename**: the user's state carried from the replaced (or previous)
//!   file's row to the new one's, and the old row dropped, in one transaction, the drop only
//!   if the old file is known gone ([`gone`]); the old file's row is found by the mapping,
//!   else by its last components among the library's rows (one row only: two alike are no
//!   answer).
//! - **A file deleted**, **a title deleted with its files**, **a title the instance no longer
//!   has** (its list compared): the rows dropped at once, not after `KEEP_MISSING`, only
//!   where the place's root lists and the file's `stat` says it isn't there; anything else
//!   is left to the scans. A title removed with its files kept changes nothing.
//! - **A title matched by its name to another than the instance has its folder under** (its
//!   list compared): matched anew by the instance's id (`tern_library::arr::rematch`).
//!
//! Nothing is written to a share: the folders are listed and the files `stat`ed through the
//! scanner's read-only [`Source`]. The journal says what was done and how many rows, never a
//! path, a title or an id.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tern_library::arr::Service;
use tern_library::arr::TitleList;
use tern_library::arr::events::{ArrEvent, ArrTitle, TitleRef};
use tern_library::arr::paths::{self, Mapping};
use tern_library::arr::rematch::{self, Named};
use tern_library::scan::{self, Control, Hint, Source};
use tern_library::store::meta::TitleKind;
use tern_library::store::{FileAt, FileId, Library, PlaceId};

/// Events waiting for the scanner at most (past it, one is lost: the scans cover it).
pub(crate) const TOLD_QUEUE: usize = 256;
/// The rows a title list's comparison looks at most each time.
pub(crate) const MAX_CHECKS: usize = 500;

/// When what is told is carried out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ArrTiming {
    /// The history read this often while an instance is set up (and at start and wake);
    /// none: never (a test's).
    pub(crate) catch_up: Option<Duration>,
    /// The title lists compared this often (and at start).
    pub(crate) titles: Duration,
    /// An event waits this long first.
    pub(crate) debounce: Duration,
    /// The waits before a file the share doesn't show yet is looked for again.
    pub(crate) retry: Vec<Duration>,
    /// The waits before a history or a title list that couldn't be read is asked again, in
    /// turn (at start and wake the network may come late); past them, the usual rhythm.
    pub(crate) failed: Vec<Duration>,
    /// An import's row not matched within this is said under its file's name
    /// ([`super::arrivals`]).
    pub(crate) arrival_wait: Duration,
    /// A title's imported rows are said together once none came in this long.
    pub(crate) settle: Duration,
}

impl ArrTiming {
    /// The box's: every 5 min, the lists hourly, 5 s, then 10 s, 30 s and 2 min; a failed
    /// read again after 30 s, 1 min, 2 min; an arrival said unmatched after 10 min, a
    /// title's rows settled 8 s.
    pub(crate) fn on_the_box() -> ArrTiming {
        ArrTiming {
            catch_up: Some(Duration::from_secs(5 * 60)),
            titles: Duration::from_secs(3600),
            debounce: Duration::from_secs(5),
            retry: vec![
                Duration::from_secs(10),
                Duration::from_secs(30),
                Duration::from_secs(120),
            ],
            failed: vec![
                Duration::from_secs(30),
                Duration::from_secs(60),
                Duration::from_secs(120),
            ],
            arrival_wait: Duration::from_secs(10 * 60),
            settle: Duration::from_secs(8),
        }
    }
}

/// Something an instance told.
#[derive(Clone, Debug)]
pub(crate) enum Tell {
    Event(ArrEvent),
    /// Its titles and root folders, to compare.
    Titles(TitleList),
}

/// A [`Tell`] waiting for the scanner.
#[derive(Clone, Debug)]
pub(crate) struct Told {
    pub(crate) service: Service,
    pub(crate) tell: Tell,
    pub(crate) due: Instant,
    /// The times the file was looked for already.
    pub(crate) tries: usize,
}

/// The queue's end the senders see: `false` when it is full.
pub(crate) fn push(queue: &mut VecDeque<Told>, told: Told) -> bool {
    if queue.len() >= TOLD_QUEUE {
        return false;
    }
    queue.push_back(told);
    true
}

/// What carrying one out did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Done {
    /// Rows added, changed, moved, missing or back.
    pub(crate) scanned: usize,
    pub(crate) carried: usize,
    pub(crate) dropped: usize,
    /// Rows to be matched anew by the instance's id.
    pub(crate) rematched: usize,
}

impl Done {
    pub(crate) fn changed(&self) -> bool {
        self.scanned + self.carried + self.dropped + self.rematched > 0
    }

    fn add(&mut self, o: Done) {
        self.scanned += o.scanned;
        self.carried += o.carried;
        self.dropped += o.dropped;
        self.rematched += o.rematched;
    }
}

/// Whether the file `path` of the place at `root` is known gone: the root lists (the place
/// is reachable) and the file's `stat` says it isn't there. `reachable` keeps each root's
/// answer for one event.
pub(crate) fn gone(
    src: &mut dyn Source,
    reachable: &mut HashMap<PathBuf, bool>,
    root: &Path,
    path: &Path,
) -> bool {
    let up = *reachable
        .entry(root.to_path_buf())
        .or_insert_with(|| src.list(root).is_ok());
    up && matches!(src.stat(path), Err(e) if e.kind() == io::ErrorKind::NotFound)
}

/// The folder of `rel` in its place (empty: the place's own).
fn parent(rel: &[u8]) -> &[u8] {
    match rel.iter().rposition(|&b| b == b'/') {
        Some(i) => &rel[..i],
        None => &[],
    }
}

fn hint(service: Service, title: &TitleRef) -> Option<Hint> {
    let h = Hint {
        film: service == Service::Radarr,
        tmdb: title.tmdb,
        tvdb: title.tvdb,
    };
    (h.tmdb.is_some() || h.tvdb.is_some()).then_some(h)
}

/// What the events carried out together share: the folders scanned (each once), the rows
/// each had before its scan, and the rows imports added (for [`super::arrivals`]).
#[derive(Default)]
pub(crate) struct Batch {
    scanned: HashMap<(PathBuf, Vec<u8>), HashSet<FileId>>,
    /// The rows an import (not an upgrade) added: new to their folder's scan.
    pub(crate) arrived: Vec<FileId>,
}

/// The rows of `folder` in the place at `root`, there (not missing).
fn rows_there(lib: &mut Library, root: &Path, folder: &[u8]) -> HashSet<FileId> {
    let Ok(places) = lib.places() else {
        return HashSet::new();
    };
    let Some(place) = places.into_iter().find(|p| p.root == root) else {
        return HashSet::new();
    };
    lib.files_below(place.id, folder)
        .map(|rows| {
            rows.into_iter()
                .filter(|r| !r.missing)
                .map(|r| r.id)
                .collect()
        })
        .unwrap_or_default()
}

/// The scanner's side of what is told: each instance's mapping, learnt as events come.
#[derive(Default)]
pub(crate) struct Teller {
    /// Each instance's mappings: one for each prefix learnt (an instance whose root folders
    /// are on several shares has several).
    mappings: HashMap<Service, Vec<Mapping>>,
}

/// Where a file of an instance is on the box.
struct Located {
    root: PathBuf,
    rel: Vec<u8>,
}

impl Teller {
    /// The box's path of the instance's `path` by the first mapping that has it.
    fn to_box(&self, service: Service, path: &str) -> Option<PathBuf> {
        self.mappings
            .get(&service)?
            .iter()
            .find_map(|m| m.to_box(path))
    }

    /// The candidates of the instance's `path` on the box, by each mapping that has it.
    fn all_to_box(&self, service: Service, path: &str) -> Vec<PathBuf> {
        self.mappings
            .get(&service)
            .map(|ms| ms.iter().filter_map(|m| m.to_box(path)).collect())
            .unwrap_or_default()
    }

    /// `m` kept for `service`, in the place of one with the same prefix (the longest
    /// prefixes first).
    fn remember(&mut self, service: Service, m: Mapping) {
        let ms = self.mappings.entry(service).or_default();
        ms.retain(|k| k.from != m.from);
        ms.push(m);
        ms.sort_by_key(|k| std::cmp::Reverse(k.from.len()));
    }

    /// The place among `places` holding the instance's file `file`, which is there
    /// (`stat`): by the instance's mapping if it still finds it, else by one learnt anew.
    fn locate(
        &mut self,
        service: Service,
        file: &str,
        places: &[PathBuf],
        src: &mut dyn Source,
    ) -> Option<Located> {
        let split = |b: &Path| -> Option<Located> {
            let root = places.iter().find(|p| b.starts_with(p))?;
            let rel = b.strip_prefix(root).ok()?;
            Some(Located {
                root: root.clone(),
                rel: std::os::unix::ffi::OsStrExt::as_bytes(rel.as_os_str()).to_vec(),
            })
        };
        for b in self.all_to_box(service, file) {
            if src.stat(&b).is_ok()
                && let Some(l) = split(&b)
            {
                return Some(l);
            }
        }
        let m = paths::learn(file, places, 2, &mut |p: &Path| src.stat(p).is_ok())?;
        let b = m.to_box(file)?;
        let l = split(&b)?;
        self.remember(service, m);
        Some(l)
    }

    /// The library's row of the instance's file `file` (which may be gone): where the
    /// mapping puts it if a row is there, else the one row whose last components are the
    /// path's (from the folder and the file up, until one is left).
    fn row_of(&self, service: Service, file: &str, lib: &mut Library) -> Option<FileAt> {
        for b in self.all_to_box(service, file) {
            if let Ok(Some(row)) = lib.file_at_path(&b) {
                return Some(row);
            }
        }
        for k in 2..=paths::depth(file) {
            let tail = paths::tail(file, k)?;
            let rows = lib.files_ending(&tail).ok()?;
            match rows.len() {
                0 => return None,
                1 => return rows.into_iter().next(),
                _ => continue,
            }
        }
        None
    }

    /// The library's rows in the instance's folder `folder`: below where the mapping puts
    /// it, else in the one place and folder whose last components are the folder's.
    fn rows_in(&self, service: Service, folder: &str, lib: &mut Library) -> Vec<FileAt> {
        if let Some(b) = self.to_box(service, folder)
            && let Ok(places) = lib.places()
            && let Some(place) = places.iter().find(|p| b.starts_with(&p.root))
            && let Ok(rel) = b.strip_prefix(&place.root)
        {
            let rel = std::os::unix::ffi::OsStrExt::as_bytes(rel.as_os_str()).to_vec();
            if let Ok(rows) = lib.files_below(place.id, &rel)
                && !rows.is_empty()
            {
                return rows;
            }
        }
        for k in 1..=paths::depth(folder).min(4) {
            let Some(name) = paths::tail(folder, k) else {
                break;
            };
            let Ok(rows) = lib.files_in_folders_named(&name) else {
                break;
            };
            // grouped by their place and the folder's path in it
            let mut groups: HashMap<(PlaceId, Vec<u8>), Vec<FileAt>> = HashMap::new();
            for r in rows {
                let at = folder_in(&r.rel, &name);
                groups.entry((r.place, at)).or_default().push(r);
            }
            match groups.len() {
                0 => return Vec::new(),
                1 => return groups.into_values().next().unwrap_or_default(),
                _ => continue,
            }
        }
        Vec::new()
    }

    /// Carries out `told` among `places`; `Err` gives it back to be tried again.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn carry_out(
        &mut self,
        told: &Told,
        lib: &mut Library,
        src: &mut dyn Source,
        places: &[PathBuf],
        now: i64,
        ctl: &dyn Control,
        batch: &mut Batch,
    ) -> Result<Done, ()> {
        let service = told.service;
        let name = service.name();
        let mut reachable: HashMap<PathBuf, bool> = HashMap::new();
        match &told.tell {
            Tell::Event(ArrEvent::Imported {
                title,
                file,
                replaced,
                upgrade,
            }) => {
                let hint = hint(service, title);
                let Some(new) = self.locate(service, file, places, src) else {
                    return Err(());
                };
                let mut done = self.scan(lib, src, &new, now, ctl, hint.as_ref(), batch)?;
                let Ok(Some(row)) = lib.file_at_path(&new.root.join(rel_path(&new.rel))) else {
                    return Err(());
                };
                // a row new to its folder's scan, not an upgrade's: an arrival
                let folder = (new.root.clone(), parent(&new.rel).to_vec());
                if !*upgrade
                    && replaced.is_empty()
                    && !row.missing
                    && batch
                        .scanned
                        .get(&folder)
                        .is_some_and(|before| !before.contains(&row.id))
                    && !batch.arrived.contains(&row.id)
                {
                    batch.arrived.push(row.id);
                }
                for old in replaced {
                    done.add(self.succeed(service, old, &row, lib, src, &mut reachable));
                }
                log!(
                    "library: {name} told of an import: {} row(s) written, {} state(s) carried, {} row(s) dropped",
                    done.scanned,
                    done.carried,
                    done.dropped
                );
                Ok(done)
            }
            Tell::Event(ArrEvent::Renamed { title, files }) => {
                let hint = hint(service, title);
                let mut done = Done::default();
                let mut missing = false;
                for f in files {
                    let Some(new) = self.locate(service, &f.path, places, src) else {
                        missing = true;
                        continue;
                    };
                    done.add(self.scan(lib, src, &new, now, ctl, hint.as_ref(), batch)?);
                    let Ok(Some(row)) = lib.file_at_path(&new.root.join(rel_path(&new.rel))) else {
                        missing = true;
                        continue;
                    };
                    done.add(self.succeed(service, &f.previous, &row, lib, src, &mut reachable));
                }
                if missing && !done.changed() {
                    return Err(());
                }
                log!(
                    "library: {name} told of a rename: {} row(s) written, {} state(s) carried, {} row(s) dropped",
                    done.scanned,
                    done.carried,
                    done.dropped
                );
                Ok(done)
            }
            Tell::Event(ArrEvent::FileDeleted { file, .. }) => {
                let mut done = Done::default();
                if let Some(row) = self.row_of(service, file, lib) {
                    done.dropped += drop_if_gone(lib, src, &mut reachable, &[row]);
                }
                log!(
                    "library: {name} told of a file deleted: {} row(s) dropped",
                    done.dropped
                );
                Ok(done)
            }
            Tell::Event(ArrEvent::TitleDeleted {
                title,
                files_deleted,
            }) => {
                let mut done = Done::default();
                if let (true, Some(folder)) = (*files_deleted, &title.folder) {
                    let rows = self.rows_in(service, folder, lib);
                    done.dropped += drop_if_gone(lib, src, &mut reachable, &rows);
                }
                log!(
                    "library: {name} told of a title deleted{}: {} row(s) dropped",
                    if *files_deleted {
                        " with its files"
                    } else {
                        ", its files kept"
                    },
                    done.dropped
                );
                Ok(done)
            }
            Tell::Titles(list) => Ok(self.compare(service, list, lib, src, places, &mut reachable)),
        }
    }

    /// The folder of `at` scanned, once for the events carried out together.
    #[allow(clippy::too_many_arguments)]
    fn scan(
        &self,
        lib: &mut Library,
        src: &mut dyn Source,
        at: &Located,
        now: i64,
        ctl: &dyn Control,
        hint: Option<&Hint>,
        batch: &mut Batch,
    ) -> Result<Done, ()> {
        let folder = parent(&at.rel).to_vec();
        let key = (at.root.clone(), folder.clone());
        if batch.scanned.contains_key(&key) {
            return Ok(Done::default());
        }
        let before = rows_there(lib, &at.root, &folder);
        batch.scanned.insert(key, before);
        match scan::scan_folder(lib, src, &at.root, &folder, now, ctl, hint) {
            Ok(r) => Ok(Done {
                scanned: r.new + r.changed + r.moved + r.back + r.missing + r.rerecognised,
                ..Done::default()
            }),
            Err(e) => {
                log!("library: a folder an instance named can't be scanned: {e:?}");
                batch.scanned.remove(&(at.root.clone(), folder));
                Err(())
            }
        }
    }

    /// The instance's `old` file replaced by (or renamed to) `new`'s row: its row's state
    /// carried to `new`, and the row dropped if the file is gone, in one transaction.
    fn succeed(
        &self,
        service: Service,
        old: &str,
        new: &FileAt,
        lib: &mut Library,
        src: &mut dyn Source,
        reachable: &mut HashMap<PathBuf, bool>,
    ) -> Done {
        let Some(row) = self.row_of(service, old, lib) else {
            return Done::default();
        };
        if row.id == new.id {
            return Done::default();
        }
        let gone = gone(src, reachable, &row.root, &row.path());
        let done = lib.transaction(|lib| {
            let carried = lib.carry_state(row.id, new.id)?;
            let dropped = gone && lib.drop_file(row.id)?;
            Ok(Done {
                carried: usize::from(carried),
                dropped: usize::from(dropped),
                ..Done::default()
            })
        });
        match done {
            Ok(d) => d,
            Err(e) => {
                log!("library: carrying a file's state failed: {e}");
                Done::default()
            }
        }
    }

    /// The instance's titles against the library's rows, root folder by root folder: the
    /// rows of a title it no longer has, or has without a file, dropped where known gone (at
    /// most [`MAX_CHECKS`] looked at in all), and those matched to another title than the
    /// instance has their folder under matched anew by its id. Each root folder needs a
    /// mapping: learnt from its titles' files (Radarr's) or folders (Sonarr's) when none has
    /// it.
    fn compare(
        &mut self,
        service: Service,
        list: &TitleList,
        lib: &mut Library,
        src: &mut dyn Source,
        places: &[PathBuf],
        reachable: &mut HashMap<PathBuf, bool>,
    ) -> Done {
        let name = service.name();
        let mut checks: Vec<FileAt> = Vec::new();
        let mut unmapped = 0;
        let mut seen: HashSet<FileId> = HashSet::new();
        let mut named: HashMap<FileId, Named> = HashMap::new();
        let folders: Vec<(Vec<&str>, &ArrTitle)> = list
            .titles
            .iter()
            .filter_map(|t| Some((paths::parts(&t.folder)?, t)))
            .collect();
        for root in &list.roots {
            if self.to_box(service, root).is_none() {
                let under = TitleList {
                    roots: vec![root.clone()],
                    titles: list
                        .titles
                        .iter()
                        .filter(|t| {
                            paths::parts(&t.folder).is_some_and(|p| {
                                let p: Vec<String> = p.iter().map(|c| c.to_string()).collect();
                                paths::below(&p, root)
                            })
                        })
                        .cloned()
                        .collect(),
                };
                if let Some(m) = learn_from_titles(&under, places, src) {
                    self.remember(service, m);
                }
            }
            let Some(dir) = self.to_box(service, root) else {
                unmapped += 1;
                continue;
            };
            let Some(m) = self
                .mappings
                .get(&service)
                .and_then(|ms| ms.iter().find(|m| m.to_box(root).is_some()).cloned())
            else {
                continue;
            };
            let Ok(all) = lib.places() else {
                continue;
            };
            let Some(place) = all.into_iter().find(|p| dir.starts_with(&p.root)) else {
                continue;
            };
            let rel = dir
                .strip_prefix(&place.root)
                .map(|r| std::os::unix::ffi::OsStrExt::as_bytes(r.as_os_str()).to_vec())
                .unwrap_or_default();
            let Ok(rows) = lib.files_below(place.id, &rel) else {
                continue;
            };
            for row in rows {
                if seen.contains(&row.id) {
                    continue;
                }
                let Some(inst) = m.to_instance(&row.path()) else {
                    continue;
                };
                let (has, title) = title_of(&folders, &inst);
                if let Some((folder, t)) = title
                    && let Some(tmdb) = t.tmdb
                    && !row.missing
                {
                    let own = t.file.as_deref().and_then(paths::parts);
                    named.entry(row.id).or_insert_with(|| Named {
                        row: row.clone(),
                        folder: folder.to_string(),
                        tmdb,
                        tvdb: t.tvdb,
                        own: own.is_some_and(|f| f == inst),
                    });
                }
                if !has {
                    seen.insert(row.id);
                    checks.push(row);
                }
            }
        }
        if unmapped > 0 {
            log!("library: {name}: {unmapped} root folder(s) not compared: not found on the box");
        }
        let more = checks.len().saturating_sub(MAX_CHECKS);
        checks.truncate(MAX_CHECKS);
        let dropped = drop_if_gone(lib, src, reachable, &checks);
        if dropped > 0 || more > 0 {
            log!(
                "library: {name}'s titles compared: {} row(s) of titles gone looked at, {dropped} dropped{}",
                checks.len(),
                if more > 0 {
                    format!(", {more} left for the next time")
                } else {
                    String::new()
                }
            );
        }
        let kind = match service {
            Service::Radarr => TitleKind::Film,
            Service::Sonarr => TitleKind::Show,
        };
        let named: Vec<Named> = named.into_values().collect();
        let rematched = rematch::rematch(lib, kind, &named).unwrap_or_else(|e| {
            log!("library: matching by {name}'s ids failed: {e}");
            0
        });
        if rematched > 0 {
            log!(
                "library: {name} has {rematched} file(s) under another title than their names gave: matched anew by its id"
            );
        }
        Done {
            dropped,
            rematched,
            ..Done::default()
        }
    }
}

/// Of the titles in `folders` (each by its folder's components), whether one with a file has
/// `inst` in its folder, and the title whose folder is the nearest above it, with that
/// folder's name; no title when two of different ids share it.
fn title_of<'a>(
    folders: &[(Vec<&'a str>, &'a ArrTitle)],
    inst: &[String],
) -> (bool, Option<(&'a str, &'a ArrTitle)>) {
    let mut has = false;
    let mut nearest: Option<&(Vec<&str>, &ArrTitle)> = None;
    let mut two = false;
    for f in folders {
        if f.0.len() > inst.len() || f.0.iter().zip(inst).any(|(a, b)| a != b) {
            continue;
        }
        has |= f.1.has_file;
        match nearest {
            Some(n) if n.0.len() > f.0.len() => {}
            Some(n) if n.0.len() == f.0.len() => two |= n.1.tmdb != f.1.tmdb,
            _ => (nearest, two) = (Some(f), false),
        }
    }
    let title = nearest
        .filter(|_| !two)
        .and_then(|(p, t)| Some((*p.last()?, *t)));
    (has, title)
}

/// The path of `rel` (bytes) as a relative path.
fn rel_path(rel: &[u8]) -> PathBuf {
    PathBuf::from(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(rel))
}

/// The folder in `rel` named `name` (components): `rel` up to it, it included.
fn folder_in(rel: &[u8], name: &[u8]) -> Vec<u8> {
    if rel.starts_with(name) && rel.get(name.len()) == Some(&b'/') {
        return name.to_vec();
    }
    let mut inner = vec![b'/'];
    inner.extend_from_slice(name);
    inner.push(b'/');
    match rel.windows(inner.len()).position(|w| w == inner.as_slice()) {
        Some(i) => rel[..i + inner.len() - 1].to_vec(),
        None => rel.to_vec(),
    }
}

/// The rows of `rows` whose files are known gone dropped, each in a transaction of its own;
/// how many.
fn drop_if_gone(
    lib: &mut Library,
    src: &mut dyn Source,
    reachable: &mut HashMap<PathBuf, bool>,
    rows: &[FileAt],
) -> usize {
    let mut n = 0;
    for r in rows {
        if !gone(src, reachable, &r.root, &r.path()) {
            continue;
        }
        match lib.drop_file(r.id) {
            Ok(true) => n += 1,
            Ok(false) => {}
            Err(e) => log!("library: dropping a row an instance said gone failed: {e}"),
        }
    }
    n
}

/// A mapping learnt from a title list: from the first titles with a file (Radarr's file, two
/// components at least; Sonarr's folder, one), and only if another title, if any, is found
/// through it too.
fn learn_from_titles(
    list: &TitleList,
    places: &[PathBuf],
    src: &mut dyn Source,
) -> Option<Mapping> {
    let probes: Vec<(&str, usize)> = list
        .titles
        .iter()
        .filter(|t| t.has_file)
        .map(|t| match &t.file {
            Some(f) => (f.as_str(), 2),
            None => (t.folder.as_str(), 1),
        })
        .take(8)
        .collect();
    let mut exists = |p: &Path, folder: bool| -> bool {
        if folder {
            src.list(p).is_ok_and(|l| !l.entries.is_empty())
        } else {
            src.stat(p).is_ok()
        }
    };
    for (i, (path, min)) in probes.iter().enumerate() {
        let folder = *min == 1;
        let Some(m) = paths::learn(path, places, *min, &mut |p: &Path| exists(p, folder)) else {
            continue;
        };
        let others: Vec<&(&str, usize)> = probes.iter().skip(i + 1).take(3).collect();
        let confirmed = others.is_empty()
            || others
                .iter()
                .any(|(p, min)| m.to_box(p).is_some_and(|b| exists(&b, *min == 1)));
        if confirmed {
            return Some(m);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_found_in_a_row_s_path() {
        assert_eq!(
            folder_in(b"F (2020)/f.mkv", b"F (2020)"),
            b"F (2020)".to_vec()
        );
        assert_eq!(
            folder_in(b"films/F (2020)/f.mkv", b"F (2020)"),
            b"films/F (2020)".to_vec()
        );
        assert_eq!(folder_in(b"tv/S/Season 1/e.mkv", b"tv/S"), b"tv/S".to_vec());
        assert_eq!(parent(b"a/b/c.mkv"), b"a/b");
        assert_eq!(parent(b"c.mkv"), b"");
    }
}
