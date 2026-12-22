// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The subtitle files beside a film, looked up on its share when it opens: its folder listed,
//! the subtitle folders in it (`Subs`), and in those the folder with the film's own name;
//! which files are its is told by their names alone (`tern_core::subfile`). Everything is only
//! listed and read (`tern_core::readonly`). Bounded: [`MAX_ENTRIES`] names of a folder,
//! [`MAX_SUBTITLE_FOLDERS`] of them, a `stat` for [`MAX_STATS`] files whose names fit, the
//! `.idx` of [`MAX_PAIRS`] VobSub pairs read for the languages in it.

use std::path::{Path, PathBuf};

use tern_core::readonly;
use tern_core::subfile::{self, ExternalSub, Film, Folder, Found};
use tern_core::vobsub;

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("player: {}", format!($($arg)*)) };
}

/// Names taken of a folder.
const MAX_ENTRIES: usize = 10_000;
/// Subtitle folders looked into beside a film (`Subs` and `Subtitles`; two that differ in
/// case).
const MAX_SUBTITLE_FOLDERS: usize = 4;
/// Files looked at in one folder.
const MAX_STATS: usize = 2 * subfile::MAX_FILES;
const MAX_PAIRS: usize = 4;

/// A subtitle track beside the film.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Beside {
    pub path: PathBuf,
    /// The `.sub` of a VobSub pair (`path` is its `.idx`).
    pub pictures: Option<PathBuf>,
    pub sub: ExternalSub,
}

/// The names in `dir` (at most [`MAX_ENTRIES`]), and whether those are all.
fn names(dir: &Path) -> std::io::Result<(Vec<String>, bool)> {
    let mut out = Vec::new();
    for e in readonly::read_dir(dir)?.flatten() {
        if out.len() >= MAX_ENTRIES {
            return Ok((out, false));
        }
        out.push(e.file_name().to_string_lossy().into_owned());
    }
    Ok((out, true))
}

/// The files of `film` among the `names` of the folder `path` under `dir`, with their sizes.
fn folder(film: &Film, dir: &Path, path: &str, own: bool, names: &[String]) -> Folder {
    let at = dir.join(path);
    let names = names
        .iter()
        .filter(|n| film.wants(n, own))
        .take(MAX_STATS)
        .map(|n| {
            let file = readonly::metadata(&at.join(n)).ok().filter(|m| m.is_file());
            (n.clone(), file.map_or(0, |m| m.len()))
        })
        .collect();
    Folder {
        path: path.to_string(),
        own,
        names,
    }
}

/// The subtitle tracks beside the film at `path`: those in its folder, then those in the
/// subtitle folders there. Empty when there is none, or the folder can't be listed (logged).
pub fn subtitles(path: &Path) -> Vec<Beside> {
    let (Some(dir), Some(media)) = (path.parent(), path.file_name()) else {
        return Vec::new();
    };
    let dir = match dir.as_os_str().is_empty() {
        true => Path::new("."),
        false => dir,
    };
    let (here, all) = match names(dir) {
        Ok(got) => got,
        Err(e) => {
            log!("subtitle files: can't list {}: {e}", dir.display());
            return Vec::new();
        }
    };
    let film = Film::new(&media.to_string_lossy(), here.iter().map(String::as_str));
    // (a folder too full to read whole may hold other films)
    let alone = film.alone() && all;
    let mut folders = vec![folder(&film, dir, "", false, &here)];
    let subtitle_folders = here.iter().filter(|n| subfile::is_subtitle_folder(n));
    for name in subtitle_folders.take(MAX_SUBTITLE_FOLDERS) {
        let path = format!("{name}/");
        // a file of that name, or a folder that can't be read
        let Ok((inside, _)) = names(&dir.join(&path)) else {
            continue;
        };
        folders.push(folder(&film, dir, &path, alone, &inside));
        // the folder of an episode's own
        if let Some(own) = inside.iter().find(|n| film.is_own_folder(n)) {
            let path = format!("{path}{own}/");
            if let Ok((files, _)) = names(&dir.join(&path)) {
                folders.push(folder(&film, dir, &path, true, &files));
            }
        }
    }
    let Found { subs, too_large } = film.find(&folders);
    if !too_large.is_empty() {
        log!(
            "{} subtitle file(s) left out, larger than {} MB (text), {} MB (.sup) or {} MB (.sub): {}{}",
            too_large.len(),
            subfile::MAX_TEXT_BYTES >> 20,
            subfile::MAX_SUP_BYTES >> 20,
            vobsub::MAX_SUB_BYTES >> 20,
            too_large[..too_large.len().min(4)].join(", "),
            if too_large.len() > 4 { ", …" } else { "" }
        );
    }
    let mut out = Vec::new();
    let mut pairs = 0;
    for x in subs {
        let path = dir.join(&x.file);
        if x.codec != subfile::VOBSUB {
            out.push(Beside {
                path,
                pictures: None,
                sub: x,
            });
            continue;
        }
        pairs += 1;
        if pairs > MAX_PAIRS {
            log!(
                "subtitles: more than {MAX_PAIRS} VobSub pairs, {} left out",
                x.file
            );
            continue;
        }
        match vobsub::read_index(&path) {
            Ok(index) => {
                if index.languages.is_empty() {
                    log!("subtitles: {} lists no pictures", x.file);
                }
                let pictures = dir.join(&x.sub);
                let tracks = subfile::vobsub_tracks(&x, &index);
                out.extend(tracks.into_iter().map(|sub| Beside {
                    path: path.clone(),
                    pictures: Some(pictures.clone()),
                    sub,
                }));
            }
            Err(e) => log!("subtitles: {} can't be read: {e}", x.file),
        }
    }
    out.truncate(subfile::MAX_FILES);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A film library in a scratch folder, deleted on drop.
    struct Library(PathBuf);

    impl Library {
        fn new(tag: &str, files: &[&str]) -> Library {
            let id = std::process::id();
            let root = std::env::temp_dir().join(format!("tern-beside-{tag}-{id}"));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).expect("a folder");
            let l = Library(root);
            for f in files {
                l.put(f, b"x");
            }
            l
        }

        fn put(&self, file: &str, bytes: &[u8]) {
            let path = self.0.join(file);
            fs::create_dir_all(path.parent().expect("a folder")).expect("made");
            fs::write(path, bytes).expect("written");
        }

        /// The tracks of `film`: their paths from its folder, and their languages.
        fn of(&self, film: &str) -> Vec<(String, String)> {
            let path = self.0.join(film);
            let dir = path.parent().expect("a folder").to_path_buf();
            let name = |b: &Beside| {
                let rel = b.path.strip_prefix(&dir).expect("beside the film");
                rel.to_string_lossy().into_owned()
            };
            let found = subtitles(&path);
            found
                .iter()
                .map(|b| (name(b), b.sub.language.clone()))
                .collect()
        }
    }

    impl Drop for Library {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn said(got: &[(String, String)]) -> Vec<(&str, &str)> {
        got.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect()
    }

    #[test]
    fn a_film_s_folder_and_its_subtitle_folders_are_looked_through() {
        let l = Library::new(
            "film",
            &[
                "Film/Film.mkv",
                "Film/Film.en.srt",
                "Film/English.srt",
                "Film/SUBS/2_English.srt",
                "Film/SUBS/10_French.srt",
                "Film/SUBS/Another.English.srt",
                "Film/SUBS/deeper/3_German.srt",
                "Film/SUBS/Film/4_Italian.srt",
                "Film/Subtitles/Film.de.srt",
                "Film/Extras/Film.nl.srt",
            ],
        );
        fs::create_dir(l.0.join("Film/SUBS/5_Polish.srt")).expect("a folder named as a file");
        let mut got = l.of("Film/Film.mkv");
        // (the two folders in the order the file system lists them)
        let folders = got.split_off(1);
        assert_eq!(said(&got), [("Film.en.srt", "eng")]);
        let (mut subs, other): (Vec<_>, Vec<_>) = folders
            .into_iter()
            .partition(|(f, _)| f.starts_with("SUBS"));
        assert_eq!(said(&other), [("Subtitles/Film.de.srt", "deu")]);
        assert_eq!(
            said(&subs),
            [
                ("SUBS/2_English.srt", "eng"),
                ("SUBS/10_French.srt", "fra"),
                ("SUBS/Film/4_Italian.srt", "ita"),
            ]
        );
        subs.clear();
        // another film put there: only what is named after each
        l.put("Film/Other.mkv", b"x");
        let got = l.of("Film/Film.mkv");
        assert!(
            !got.iter().any(|(f, _)| f == "SUBS/2_English.srt"),
            "{got:?}"
        );
        assert!(got.iter().any(|(f, _)| f == "SUBS/Film/4_Italian.srt"));
        assert_eq!(l.of("Film/Other.mkv"), []);
    }

    #[test]
    fn an_episode_takes_its_own_folder_s_files() {
        let l = Library::new(
            "season",
            &[
                "S/Show.S01E01.mkv",
                "S/Show.S01E02.mkv",
                "S/Subs/2_English.srt",
                "S/Subs/Show.S01E01/2_English.srt",
                "S/Subs/Show.S01E02/2_English.srt",
                "S/Subs/Show.S01E02/3_English.srt",
                "S/Subs/Show.S01E02/Show.S01E01.de.srt",
                "S/Subs/Show.S01E02.fr.srt",
            ],
        );
        assert_eq!(
            said(&l.of("S/Show.S01E01.mkv")),
            [("Subs/Show.S01E01/2_English.srt", "eng")]
        );
        assert_eq!(
            said(&l.of("S/Show.S01E02.mkv")),
            [
                ("Subs/Show.S01E02.fr.srt", "fra"),
                ("Subs/Show.S01E02/2_English.srt", "eng"),
                ("Subs/Show.S01E02/3_English.srt", "eng"),
            ]
        );
    }

    #[test]
    fn a_vobsub_pair_gives_a_track_a_language_and_a_broken_one_none() {
        let l = Library::new("pair", &["F.mkv", "F.sub", "Subs/F.idx", "Subs/F.sub"]);
        l.put(
            "F.idx",
            b"size: 720x576\nid: en, index: 0\ntimestamp: 00:00:01:000, filepos: 0\n\
              id: fr, index: 1\ntimestamp: 00:00:02:000, filepos: 800\n",
        );
        let got = subtitles(&l.0.join("F.mkv"));
        let tracks: Vec<(&str, u8)> = got
            .iter()
            .map(|b| (b.sub.language.as_str(), b.sub.stream))
            .collect();
        assert_eq!(tracks, [("eng", 0), ("fra", 1)]);
        assert!(got.iter().all(|b| b.pictures == Some(l.0.join("F.sub"))));
        // an .idx past its limit isn't read
        l.put("F.idx", &vec![b'#'; vobsub::MAX_IDX_BYTES as usize + 1]);
        assert_eq!(l.of("F.mkv"), []);
    }

    #[test]
    fn what_can_t_be_listed_is_no_subtitles() {
        let l = Library::new("none", &["F.mkv", "Subs"]);
        assert_eq!(l.of("F.mkv"), []);
        assert_eq!(l.of("missing/F.mkv"), []);
        assert_eq!(subtitles(Path::new("/")), []);
    }

    #[test]
    fn the_counts_are_bounded() {
        let l = Library::new("many", &["F.mkv"]);
        for i in 0..300 {
            l.put(&format!("Subs/{i}_English.srt"), b"x");
        }
        assert_eq!(l.of("F.mkv").len(), subfile::MAX_FILES);
    }
}
