// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The subtitles got online that the box keeps for a film (docs/decisions/0021-subtitles-
//! found-online.md, point 10): where they are and what their names say. Pure names and one
//! listing, shared by who gets them (`tern-library`, `tern-host`) and who shows them
//! (`tern-media`).
//!
//! - **The folder** ([`DIR`], on the box's own card) holds one folder per film
//!   ([`film_folder`]), named by the film file's size and modified time, never by its name or
//!   path: the library finds a moved or renamed file by the same two (`tern_library::store`),
//!   so the subtitles follow it; another version put in its place (another size) starts anew,
//!   as its subtitles may not fit.
//! - **A subtitle file** ([`KeptSub`]) is always SubRip in UTF-8, checked against the film and
//!   corrected before it is written, named `<number>.<language>.<kind>.<release>.srt`:
//!   `3.por-BR.full.Some.Film.2020.1080p.WEB-GRP.srt`. The number is the order they were got
//!   in; the language an ISO 639-2/T code, with a region where the provider keeps variants
//!   apart (`por-BR`, `zho-TW`: [`crate::language::canonical`] reads both); the kind `full`,
//!   `sdh` (for the hearing impaired) or `forced`; the release what the provider says the
//!   subtitle was made for, reduced to letters, digits, `-` and `_` between dots. Any other
//!   name in a film's folder is not a subtitle (the record of what was tried).
//!
//! Nothing here writes: the one writer is `tern-library`'s, through `crate::store`, which
//! refuses the shares.

use std::fs::Metadata;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::readonly;

/// Where the program keeps them: the box's cache folder, on its own card.
pub const DIR: &str = "/storage/.cache/tern-shell/subtitles";
/// The most subtitles listed for one film: the newest.
pub const MAX_PER_FILM: usize = 32;
/// The most characters of a release in a name.
const MAX_RELEASE: usize = 120;

/// What a kept subtitle holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeptKind {
    /// Every line spoken.
    Full,
    /// Every line, and the sounds: for the hearing impaired.
    Sdh,
    /// Only what shows to someone who understands the audio.
    Forced,
}

impl KeptKind {
    fn text(self) -> &'static str {
        match self {
            KeptKind::Full => "full",
            KeptKind::Sdh => "sdh",
            KeptKind::Forced => "forced",
        }
    }
}

/// A kept subtitle, as its name has it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct KeptSub {
    /// The order it was got in for its film, from 1.
    pub number: u32,
    /// Its language: `eng`, `por-BR`.
    pub language: String,
    pub kind: KeptKind,
    /// The release it was made for as the provider says; empty when it doesn't. The track's
    /// title.
    pub release: String,
}

impl KeptSub {
    /// Its file's name (the release reduced to what a name holds).
    pub fn file_name(&self) -> String {
        let release = safe_release(&self.release);
        let dot = if release.is_empty() { "" } else { "." };
        format!(
            "{}.{}.{}{dot}{release}.srt",
            self.number,
            self.language,
            self.kind.text()
        )
    }

    /// What a file's name says; none for a name [`KeptSub::file_name`] doesn't make.
    pub fn parse(name: &str) -> Option<KeptSub> {
        let rest = name.strip_suffix(".srt")?;
        let mut parts = rest.splitn(4, '.');
        let number = parts.next()?;
        if !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let number = number.parse().ok().filter(|n| *n > 0)?;
        let language = parts.next().filter(|l| valid_language(l))?.to_string();
        let kind = match parts.next()? {
            "full" => KeptKind::Full,
            "sdh" => KeptKind::Sdh,
            "forced" => KeptKind::Forced,
            _ => return None,
        };
        let release = parts.next().unwrap_or_default().to_string();
        if release != safe_release(&release) {
            return None;
        }
        Some(KeptSub {
            number,
            language,
            kind,
            release,
        })
    }
}

/// A language as a name holds it: three lower-case letters, a region of two or three upper-case
/// letters or digits after a hyphen (`por-BR`, `spa-419`).
pub fn valid_language(tag: &str) -> bool {
    let (code, region) = match tag.split_once('-') {
        Some((c, r)) => (c, Some(r)),
        None => (tag, None),
    };
    code.len() == 3
        && code.bytes().all(|b| b.is_ascii_lowercase())
        && region.is_none_or(|r| {
            (2..=3).contains(&r.len())
                && r.bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        })
}

/// `raw` as a name holds it: runs of anything but ASCII letters, digits, `-` and `_` as one
/// dot, none at either end, at most [`MAX_RELEASE`] characters.
fn safe_release(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.chars() {
        if out.len() >= MAX_RELEASE {
            break;
        }
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('.') {
            out.push('.');
        }
    }
    out.truncate(out.trim_end_matches('.').len());
    out
}

/// The name of a film's folder under [`DIR`], from its file's size and modified time in whole
/// seconds (a share may keep no finer one).
pub fn folder_name(size: u64, modified_s: i64) -> String {
    format!("{size:x}-{:x}", modified_s.max(0))
}

/// The film's folder under `dir` ([`DIR`]) for a file's `stat`.
pub fn film_folder(dir: &Path, film: &Metadata) -> PathBuf {
    dir.join(folder_name(film.size(), film.mtime()))
}

/// The subtitles kept in a film's folder ([`film_folder`]), in the order they were got: their
/// files' paths and what their names say; the newest [`MAX_PER_FILM`]. Empty when there is no
/// such folder (nothing kept). The box's own card is read, never a share.
pub fn list(folder: &Path) -> io::Result<Vec<(PathBuf, KeptSub)>> {
    let entries = match readonly::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut out: Vec<(PathBuf, KeptSub)> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| Some((e.path(), KeptSub::parse(e.file_name().to_str()?)?)))
        .collect();
    out.sort_by(|a, b| (a.1.number, &a.0).cmp(&(b.1.number, &b.0)));
    let from = out.len().saturating_sub(MAX_PER_FILM);
    Ok(out.split_off(from))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A scratch folder, deleted on drop.
    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn sub(number: u32, language: &str, kind: KeptKind, release: &str) -> KeptSub {
        KeptSub {
            number,
            language: language.into(),
            kind,
            release: release.into(),
        }
    }

    #[test]
    fn a_name_says_what_the_file_is_and_reads_back() {
        for (s, name) in [
            (
                sub(3, "por-BR", KeptKind::Full, "Some.Film.2020.1080p.WEB-GRP"),
                "3.por-BR.full.Some.Film.2020.1080p.WEB-GRP.srt",
            ),
            (sub(1, "eng", KeptKind::Forced, ""), "1.eng.forced.srt"),
            (
                sub(12, "spa-419", KeptKind::Sdh, "a"),
                "12.spa-419.sdh.a.srt",
            ),
        ] {
            assert_eq!(s.file_name(), name);
            assert_eq!(KeptSub::parse(name), Some(s));
        }
    }

    #[test]
    fn a_release_from_the_web_is_made_safe_for_a_name() {
        let s = sub(
            1,
            "eng",
            KeptKind::Full,
            "../../etc/passwd\0 \u{202e}Film [2020] \n(x264)..",
        );
        let name = s.file_name();
        assert_eq!(name, "1.eng.full.etc.passwd.Film.2020.x264.srt");
        assert!(KeptSub::parse(&name).is_some());
        let long = sub(1, "eng", KeptKind::Full, &"x.".repeat(4000)).file_name();
        assert!(long.len() < 160, "{}", long.len());
        assert!(KeptSub::parse(&long).is_some());
    }

    #[test]
    fn other_names_are_no_subtitles() {
        for name in [
            "tried",
            "tried.srt",
            "0.eng.full.srt",
            "+1.eng.full.srt",
            "1.en.full.srt",
            "1.eng.srt",
            "1.eng.other.srt",
            "1.ENG.full.srt",
            "1.eng-b.full.srt",
            "1.eng.full.a..b.srt",
            "1.eng.full.sub",
            "99999999999.eng.full.srt",
            ".1.eng.full.srt.tmp",
        ] {
            assert_eq!(KeptSub::parse(name), None, "{name}");
        }
    }

    #[test]
    fn a_film_s_folder_is_named_by_its_size_and_time() {
        assert_eq!(folder_name(0x1234, 0x6000_0000), "1234-60000000");
        assert_eq!(folder_name(1, -5), "1-0");
    }

    #[test]
    fn the_folder_is_listed_in_order_and_bounded() {
        let t = Scratch(std::env::temp_dir().join(format!("tern-kept-{}", std::process::id())));
        fs::create_dir_all(&t.0).unwrap();
        assert_eq!(list(&t.0.join("none")).unwrap(), []);
        for n in 1..=40 {
            fs::write(t.0.join(format!("{n}.eng.full.srt")), "x").unwrap();
        }
        fs::write(t.0.join("tried"), "x").unwrap();
        fs::create_dir(t.0.join("41.eng.full.srt")).unwrap();
        let got = list(&t.0).unwrap();
        let numbers: Vec<u32> = got.iter().map(|(_, s)| s.number).collect();
        assert_eq!(numbers, (9..=40).collect::<Vec<u32>>());
        assert_eq!(got[0].0, t.0.join("9.eng.full.srt"));
    }
}
