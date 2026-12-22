// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The subtitles got online, kept on the box (ADR-0021, point 10; their folders and names:
//! `tern_core::kept`), and which of the provider's were tried for a film (point 9).
//!
//! - A subtitle is written whole or not at all, through `tern_core::store`, which refuses the
//!   shares and symbolic links; the folder is the box's cache.
//! - Beside a film's subtitles, `tried` lists the provider's numbers of those shown or found not
//!   to fit, one a line: none of them is taken again for this film.
//! - All together take at most [`LIMIT`]: past it the films not touched for the longest go, the
//!   whole folder at once, then the film's own oldest. A film keeps at most
//!   `tern_core::kept::MAX_PER_FILM`, those that are listed.

use std::collections::BTreeSet;
use std::fs::Metadata;
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use tern_core::kept::{self, KeptSub, MAX_PER_FILM};
use tern_core::{readonly, store};

/// How much all of them may take: some 300 films' worth.
pub const LIMIT: u64 = 32 << 20;
/// The record of what was tried.
const TRIED: &str = "tried";
/// The most numbers kept of a film, the newest; and how much of the record is read.
const MAX_TRIED: usize = 1_000;
const MAX_TRIED_BYTES: u64 = 64 * 1024;
/// What a small file takes on the card.
const BLOCK: u64 = 4096;

/// The kept subtitles' folder.
#[derive(Clone, Debug)]
pub struct Keeper {
    dir: PathBuf,
    limit: u64,
}

impl Keeper {
    /// `dir`: `tern_core::kept::DIR`, or a test's.
    pub fn new(dir: impl Into<PathBuf>, limit: u64) -> Keeper {
        Keeper {
            dir: dir.into(),
            limit,
        }
    }

    /// The folder of the film whose file `stat` says this.
    pub fn folder(&self, film: &Metadata) -> PathBuf {
        kept::film_folder(&self.dir, film)
    }

    /// The numbers tried for the film; none when nothing is recorded or it can't be read.
    pub fn tried(&self, folder: &Path) -> BTreeSet<u64> {
        record(folder).into_iter().collect()
    }

    /// Records `file` as tried.
    pub fn mark_tried(&self, folder: &Path, file: u64) -> io::Result<()> {
        let mut all = record(folder);
        if all.contains(&file) {
            return Ok(());
        }
        all.push(file);
        let from = all.len().saturating_sub(MAX_TRIED);
        let text: String = all[from..].iter().map(|n| format!("{n}\n")).collect();
        store::save_bytes(&folder.join(TRIED), text.as_bytes())
    }

    /// Keeps `text` as the film's next subtitle: `sub` with its number, and its file. Then makes
    /// room, as the module's comment says; failing to is no failure of this.
    pub fn save(&self, folder: &Path, sub: KeptSub, text: &str) -> io::Result<(PathBuf, KeptSub)> {
        let last = numbers(folder)?.last().map_or(0, |(n, _)| *n);
        let sub = KeptSub {
            number: last.checked_add(1).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "no number left for a subtitle")
            })?,
            ..sub
        };
        let path = folder.join(sub.file_name());
        store::save_bytes(&path, text.as_bytes())?;
        self.make_room(folder);
        Ok((path, sub))
    }

    fn make_room(&self, current: &Path) {
        // the film's own beyond what is listed
        if let Ok(own) = numbers(current) {
            let over = own.len().saturating_sub(MAX_PER_FILM);
            for (_, path) in &own[..over] {
                let _ = store::remove(path);
            }
        }
        let mut films = self.films();
        let mut total: u64 = films.iter().map(|f| f.size).sum();
        films.sort_by(|a, b| (a.used, &a.folder).cmp(&(b.used, &b.folder)));
        for f in films.iter().filter(|f| f.folder != current) {
            if total <= self.limit {
                return;
            }
            for file in &f.files {
                let _ = store::remove(file);
            }
            let _ = store::remove_empty_dir(&f.folder);
            total = total.saturating_sub(f.size);
        }
        // one film alone over the limit: its oldest, never the newest
        if let Ok(own) = numbers(current) {
            for (_, path) in &own[..own.len().saturating_sub(1)] {
                if total <= self.limit {
                    return;
                }
                let size = readonly::metadata(path).map_or(0, |m| on_card(m.len()));
                let _ = store::remove(path);
                total = total.saturating_sub(size);
            }
        }
    }

    /// Every film's folder: those named as one is, and only the files in them.
    fn films(&self) -> Vec<Folder> {
        let Ok(entries) = readonly::read_dir(&self.dir) else {
            return Vec::new();
        };
        entries
            .filter_map(Result::ok)
            .filter(|e| {
                e.file_type().is_ok_and(|t| t.is_dir())
                    && e.file_name().to_str().is_some_and(is_film_folder)
            })
            .map(|e| Folder::read(e.path()))
            .collect()
    }
}

/// Whether a name is one `kept::folder_name` makes.
fn is_film_folder(name: &str) -> bool {
    let hex = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    name.split_once('-').is_some_and(|(a, b)| hex(a) && hex(b))
}

fn on_card(len: u64) -> u64 {
    len.div_ceil(BLOCK) * BLOCK
}

/// A film's folder: what it takes, and when it was last added to.
struct Folder {
    folder: PathBuf,
    files: Vec<PathBuf>,
    size: u64,
    used: i64,
}

impl Folder {
    fn read(folder: PathBuf) -> Folder {
        let mut out = Folder {
            folder,
            files: Vec::new(),
            size: BLOCK,
            used: 0,
        };
        let entries = readonly::read_dir(&out.folder).into_iter().flatten();
        for e in entries.filter_map(Result::ok) {
            // a file itself, never through a link
            let Some(m) = e.metadata().ok().filter(Metadata::is_file) else {
                continue;
            };
            out.files.push(e.path());
            out.size += on_card(m.len());
            out.used = out.used.max(m.mtime());
        }
        out
    }
}

/// Every subtitle in a film's folder by its number, the lowest first (`kept::list` gives the
/// newest only).
fn numbers(folder: &Path) -> io::Result<Vec<(u32, PathBuf)>> {
    let entries = match readonly::read_dir(folder) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut out: Vec<(u32, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| Some((KeptSub::parse(e.file_name().to_str()?)?.number, e.path())))
        .collect();
    out.sort();
    Ok(out)
}

fn record(folder: &Path) -> Vec<u64> {
    let mut text = String::new();
    let read = readonly::MediaFile::open(&folder.join(TRIED))
        .and_then(|f| f.take(MAX_TRIED_BYTES).read_to_string(&mut text));
    if read.is_err() {
        return Vec::new();
    }
    text.lines().filter_map(|l| l.trim().parse().ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tern_core::kept::KeptKind;

    /// A scratch folder, deleted on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Scratch {
            let p = std::env::temp_dir().join(format!("tern-keep-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).expect("a folder");
            Scratch(p)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn sub(language: &str, release: &str) -> KeptSub {
        KeptSub {
            number: 0,
            language: language.into(),
            kind: KeptKind::Full,
            release: release.into(),
        }
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut n: Vec<String> = fs::read_dir(folder)
            .map(|d| {
                d.map(|e| {
                    e.expect("an entry")
                        .file_name()
                        .into_string()
                        .expect("text")
                })
                .collect()
            })
            .unwrap_or_default();
        n.sort();
        n
    }

    fn age(path: &Path, seconds: u64) {
        let t = std::time::SystemTime::now() - std::time::Duration::from_secs(seconds);
        fs::File::options()
            .write(true)
            .open(path)
            .and_then(|f| f.set_modified(t))
            .expect("aged");
    }

    #[test]
    fn kept_in_their_order_and_listed() {
        let s = Scratch::new("order");
        let k = Keeper::new(&s.0, LIMIT);
        let film = s.0.join("5f5e100-65920080");
        let (path, one) = k
            .save(&film, sub("por-BR", "A.B-GRP"), "one")
            .expect("kept");
        assert_eq!(one.number, 1);
        assert_eq!(path, film.join("1.por-BR.full.A.B-GRP.srt"));
        assert_eq!(fs::read_to_string(&path).expect("read"), "one");
        k.mark_tried(&film, 501).expect("marked");
        let (_, two) = k.save(&film, sub("eng", ""), "two").expect("kept");
        assert_eq!(two.number, 2);
        let listed = kept::list(&film).expect("listed");
        assert_eq!(
            listed.iter().map(|(_, s)| s.clone()).collect::<Vec<_>>(),
            [one, two],
            "the record isn't one of them"
        );
    }

    #[test]
    fn what_was_tried_is_remembered() {
        let s = Scratch::new("tried");
        let k = Keeper::new(&s.0, LIMIT);
        let film = s.0.join("a-1");
        assert!(k.tried(&film).is_empty());
        for n in [7, 5, 7, 9_000_000_001] {
            k.mark_tried(&film, n).expect("marked");
        }
        assert_eq!(k.tried(&film), BTreeSet::from([5, 7, 9_000_000_001]));
        // after a restart too, and whatever else a damaged record holds
        fs::write(film.join(TRIED), "5\nx\n\n-3\n 8 \n").expect("damaged");
        assert_eq!(k.tried(&film), BTreeSet::from([5, 8]));
        for n in 0..MAX_TRIED as u64 + 10 {
            if n > MAX_TRIED as u64 {
                k.mark_tried(&film, n + 100).expect("marked");
            }
        }
        let many: String = (0..2_000).map(|n| format!("{n}\n")).collect();
        fs::write(film.join(TRIED), many).expect("many");
        k.mark_tried(&film, 5_000).expect("marked");
        let left = k.tried(&film);
        assert_eq!(left.len(), MAX_TRIED);
        assert!(left.contains(&5_000) && !left.contains(&1_000));
    }

    #[test]
    fn past_the_limit_the_oldest_films_go() {
        let s = Scratch::new("limit");
        // each film: its folder, its record and a subtitle, a block each
        let k = Keeper::new(&s.0, 3 * 3 * BLOCK);
        let film = |n: u32| s.0.join(format!("{n:x}-1"));
        for n in 1..=3 {
            k.mark_tried(&film(n), 1).expect("marked");
            let (p, _) = k.save(&film(n), sub("eng", ""), "text").expect("kept");
            age(&p, 1_000 - u64::from(n) * 100);
            age(&film(n).join(TRIED), 2_000);
        }
        // what isn't a film's folder isn't touched
        fs::create_dir(s.0.join("other")).expect("a folder");
        fs::write(s.0.join("other/file"), vec![0; 100_000]).expect("a file");
        fs::write(s.0.join("loose"), "x").expect("a file");
        assert_eq!(names(&s.0).len(), 5);
        // the first one is used again: the second is the oldest now
        k.save(&film(1), sub("fra", ""), "text").expect("kept");
        assert_eq!(names(&s.0), ["1-1", "3-1", "loose", "other"]);
        k.mark_tried(&film(4), 1).expect("marked");
        k.save(&film(4), sub("eng", ""), "text").expect("kept");
        assert_eq!(names(&s.0), ["1-1", "4-1", "loose", "other"]);
        // one film alone over the limit loses its oldest, never the one just got
        let small = Keeper::new(&s.0, 3 * BLOCK);
        small.save(&film(4), sub("deu", ""), "text").expect("kept");
        assert_eq!(names(&s.0), ["4-1", "loose", "other"]);
        assert_eq!(names(&film(4)), ["2.deu.full.srt", TRIED]);
        let none = Keeper::new(&s.0, 0);
        none.save(&film(4), sub("ita", ""), "text").expect("kept");
        assert_eq!(names(&film(4)), ["3.ita.full.srt", TRIED]);
    }

    #[test]
    fn a_film_keeps_as_many_as_are_listed() {
        let s = Scratch::new("film");
        let k = Keeper::new(&s.0, LIMIT);
        let film = s.0.join("a-1");
        for _ in 0..MAX_PER_FILM + 3 {
            k.save(&film, sub("eng", ""), "text").expect("kept");
        }
        let listed = kept::list(&film).expect("listed");
        assert_eq!(listed.len(), MAX_PER_FILM);
        assert_eq!(names(&film).len(), MAX_PER_FILM);
        assert_eq!(listed[0].1.number, 4);
    }

    /// Nothing is written where Tern never writes, whatever the folder is said to be.
    #[test]
    fn never_on_a_share() {
        let k = Keeper::new("/storage/network/films", LIMIT);
        let film = Path::new("/storage/network/films/a-1");
        for e in [
            k.save(film, sub("eng", ""), "text").map(drop),
            k.mark_tried(film, 1),
            store::remove_empty_dir(film),
            store::remove_empty_dir(Path::new("a-1")),
        ] {
            assert_eq!(
                e.map_err(|e| e.kind()),
                Err(io::ErrorKind::PermissionDenied)
            );
        }
    }

    #[test]
    fn a_folder_goes_only_when_empty() {
        let s = Scratch::new("empty");
        let dir = s.0.join("a-1");
        fs::create_dir(&dir).expect("a folder");
        fs::write(dir.join("x"), "x").expect("a file");
        assert!(store::remove_empty_dir(&dir).is_err());
        fs::remove_file(dir.join("x")).expect("removed");
        store::remove_empty_dir(&dir).expect("gone");
        assert!(!dir.exists());
        store::remove_empty_dir(&dir).expect("already gone");
    }
}
