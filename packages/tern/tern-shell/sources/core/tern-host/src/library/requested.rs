// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The titles asked for through Tern (`LibraryRequest::RequestTitle` answered `Added` or
//! `AlreadyThere`): kept on the box so that an arrival of one says it was asked for
//! (`tern_api::library::Arrival::requested`), each for [`REQUESTED_FOR`].
//!
//! **Kept** in [`REQUESTED_NAME`] beside the notification entries' state
//! (`/storage/.config/tern-shell/arr-requested.conf` on the box; the core's state, not a
//! setting): `key=value` text written by `tern_core::store` (mode `0600`), one line a title,
//! `film.<TMDB id>` or `show.<TMDB id>` = when it was asked (seconds since the epoch). Read
//! once, at the first use (on the thread that uses it first); those older than
//! [`REQUESTED_FOR`] dropped at each write; at most [`REQUESTED_MAX`] kept (the oldest go).
//! A file that can't be read or written loses only this memory: the arrivals still come,
//! not marked as asked for.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tern_api::library::Kind;
use tern_core::store::{self, Store};

/// The file's name, in the folder of the notification entries' state.
pub(crate) const REQUESTED_NAME: &str = "arr-requested.conf";
/// How long a title asked for counts as asked for (`tern_api::library::REQUESTED_FOR`).
pub(crate) const REQUESTED_FOR: i64 = tern_api::library::REQUESTED_FOR.as_secs() as i64;
/// The most kept.
pub(crate) const REQUESTED_MAX: usize = 500;
/// The file's mode: the box's alone (it is what the user asked for).
const MODE: u32 = 0o600;

/// One title asked for: its kind, TMDB id, when.
pub(crate) type Asked = (Kind, u64, i64);

/// The titles asked for, shared by the requests' thread (which adds) and the threads that
/// say arrivals (which ask).
pub(crate) struct Requested {
    path: PathBuf,
    /// None until read.
    titles: Mutex<Option<Vec<Asked>>>,
}

fn prefix(kind: Kind) -> &'static str {
    match kind {
        Kind::Films => "film",
        Kind::Shows => "show",
    }
}

fn text(titles: &[Asked]) -> String {
    let mut s = Store::new();
    for (k, id, at) in titles {
        s.set(&format!("{}.{id}", prefix(*k)), &at.to_string());
    }
    s.to_text()
}

/// `titles` and those of `more`, each once with its latest time.
fn joined(titles: &[Asked], more: &[Asked], now: i64) -> Vec<Asked> {
    let mut all = [titles, more].concat();
    keep_recent(&mut all, now);
    let mut out: Vec<Asked> = Vec::new();
    for (kind, id, at) in all {
        if !out.iter().any(|(k, i, _)| (*k, *i) == (kind, id)) {
            out.push((kind, id, at));
        }
    }
    out
}

/// What the file says, those older than `now` less [`REQUESTED_FOR`] left out.
fn read(path: &Path, now: i64) -> Vec<Asked> {
    let (s, warning) = store::load(path);
    if let Some(w) = warning {
        log!("library: the titles asked for: {w}");
    }
    let mut out: Vec<Asked> = s
        .entries()
        .filter_map(|(k, v)| {
            let (kind, id) = k.split_once('.')?;
            let kind = match kind {
                "film" => Kind::Films,
                "show" => Kind::Shows,
                _ => return None,
            };
            let id = id.parse::<u64>().ok().filter(|n| *n > 0)?;
            let at = v.parse::<i64>().ok()?;
            Some((kind, id, at))
        })
        .collect();
    keep_recent(&mut out, now);
    out
}

/// Those older than [`REQUESTED_FOR`] (or from the future by more than a day: a clock set
/// back) dropped, at most [`REQUESTED_MAX`] kept (the latest).
fn keep_recent(titles: &mut Vec<Asked>, now: i64) {
    titles.retain(|(_, _, at)| now - at < REQUESTED_FOR && at - now < 24 * 3600);
    titles.sort_by_key(|(_, _, at)| std::cmp::Reverse(*at));
    titles.truncate(REQUESTED_MAX);
}

impl Requested {
    pub(crate) fn new(path: PathBuf) -> Requested {
        Requested {
            path,
            titles: Mutex::new(None),
        }
    }

    fn with<T>(&self, now: i64, f: impl FnOnce(&mut Vec<Asked>) -> T) -> T {
        let mut g = self.titles.lock().unwrap_or_else(|p| p.into_inner());
        let titles = g.get_or_insert_with(|| read(&self.path, now));
        f(titles)
    }

    /// `kind`'s title `tmdb` asked for at `now`: kept, and the file written.
    pub(crate) fn add(&self, kind: Kind, tmdb: u64, now: i64) {
        let text = self.with(now, |titles| {
            titles.retain(|(k, id, _)| !(*k == kind && *id == tmdb));
            titles.push((kind, tmdb, now));
            keep_recent(titles, now);
            text(titles)
        });
        if let Err(e) = store::save_with_mode(&self.path, text.as_bytes(), MODE) {
            log!("library: the titles asked for can't be kept: {}", e.kind());
        }
    }

    /// Those kept, for a backup.
    pub(crate) fn kept(&self, now: i64) -> Vec<Asked> {
        self.with(now, |titles| {
            keep_recent(titles, now);
            titles.clone()
        })
    }

    /// A backup's put among those asked for since. A write that fails leaves them as they
    /// were.
    pub(crate) fn restore(&self, old: &[Asked], now: i64) -> std::io::Result<()> {
        let was = self.kept(now);
        let all = joined(&was, old, now);
        if all.len() == was.len() && all.iter().all(|a| was.contains(a)) {
            return Ok(());
        }
        store::save_with_mode(&self.path, text(&all).as_bytes(), MODE)?;
        // not held while the card writes: one asked for meanwhile stays, here and in the file
        let now_all = self.with(now, |titles| {
            *titles = joined(titles, &all, now);
            titles.clone()
        });
        if now_all != all
            && let Err(e) = store::save_with_mode(&self.path, text(&now_all).as_bytes(), MODE)
        {
            log!("library: the titles asked for can't be kept: {}", e.kind());
        }
        Ok(())
    }

    /// Whether `kind`'s title `tmdb` was asked for in the [`REQUESTED_FOR`] before `now`.
    pub(crate) fn contains(&self, kind: Kind, tmdb: u64, now: i64) -> bool {
        self.with(now, |titles| {
            keep_recent(titles, now);
            titles.iter().any(|(k, id, _)| *k == kind && *id == tmdb)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;
    const DAY: i64 = 24 * 3600;

    fn scratch(line: u32) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tern-requested-{}-{line}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        dir
    }

    /// A title asked for is remembered across a restart (the file), by its kind; one asked
    /// for more than 30 days ago is forgotten, and dropped from the file at the next write.
    #[test]
    fn titles_asked_for_are_kept_30_days() {
        let dir = scratch(line!());
        let path = dir.join("arr-requested.conf");
        let r = Requested::new(path.clone());
        assert!(!r.contains(Kind::Films, 603, NOW), "nothing kept yet");
        r.add(Kind::Films, 603, NOW - 31 * DAY);
        r.add(Kind::Films, 604, NOW - 29 * DAY);
        r.add(Kind::Shows, 1399, NOW - DAY);
        let again = Requested::new(path.clone());
        assert!(!again.contains(Kind::Films, 603, NOW), "past 30 days");
        assert!(again.contains(Kind::Films, 604, NOW));
        assert!(again.contains(Kind::Shows, 1399, NOW));
        assert!(
            !again.contains(Kind::Films, 1399, NOW),
            "a film's id isn't a show's"
        );
        assert!(
            !again.contains(Kind::Films, 604, NOW + 2 * DAY),
            "its 30 days over"
        );
        again.add(Kind::Films, 605, NOW);
        let text = std::fs::read_to_string(&path).expect("the file");
        assert!(!text.contains("603"), "{text}");
        assert!(
            text.contains("film.605=") && text.contains("show.1399="),
            "{text}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A backup's come back beside those asked for since, each at its latest; a write that
    /// fails changes nothing.
    #[test]
    fn a_backup_s_are_put_among_those_since() {
        let dir = scratch(line!());
        let path = dir.join("arr-requested.conf");
        let r = Requested::new(path.clone());
        r.add(Kind::Shows, 2, NOW - DAY);
        r.add(Kind::Films, 1, NOW);
        let old = [
            (Kind::Films, 1, NOW - 3 * DAY),
            (Kind::Shows, 2, NOW),
            (Kind::Films, 3, NOW - 2 * DAY),
            (Kind::Films, 4, NOW - 40 * DAY),
        ];
        r.restore(&old, NOW).expect("restored");
        let mut kept = Requested::new(path.clone()).kept(NOW);
        kept.sort_by_key(|a| a.1);
        let wanted = [
            (Kind::Films, 1, NOW),
            (Kind::Shows, 2, NOW),
            (Kind::Films, 3, NOW - 2 * DAY),
        ];
        assert_eq!(kept, wanted);
        std::fs::remove_file(&path).expect("removed");
        std::fs::create_dir(&path).expect("in its way");
        assert!(r.restore(&[(Kind::Films, 9, NOW)], NOW).is_err());
        assert!(!r.contains(Kind::Films, 9, NOW));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file that isn't there, or has lines of no use, is no memory, not a failure; at most
    /// [`REQUESTED_MAX`] are kept, the latest.
    #[test]
    fn a_strange_file_is_no_memory() {
        let dir = scratch(line!());
        let path = dir.join("arr-requested.conf");
        std::fs::write(
            &path,
            "film.x=1\nbook.7=1800000000\nshow.8=soon\nfilm.9=1800000000\n",
        )
        .expect("written");
        let r = Requested::new(path.clone());
        assert!(r.contains(Kind::Films, 9, NOW));
        assert!(!r.contains(Kind::Shows, 8, NOW));
        for i in 0..(REQUESTED_MAX as u64 + 5) {
            r.add(Kind::Films, 1000 + i, NOW + i as i64);
        }
        let back = Requested::new(path);
        assert!(
            !back.contains(Kind::Films, 1000, NOW + 600),
            "the oldest went"
        );
        assert!(back.contains(Kind::Films, 1000 + REQUESTED_MAX as u64, NOW + 600));
        let missing = Requested::new(dir.join("none.conf"));
        assert!(!missing.contains(Kind::Films, 9, NOW));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
