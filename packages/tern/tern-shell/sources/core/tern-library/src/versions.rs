// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A film's versions (docs/decisions/0018-versions-and-collections.md): its files on the box
//! that are the same film (one TMDB title, the same part), told apart by what their names
//! say. Pure functions of the names, for the store (`store::films`).
//!
//! - **Tags** ([`quality_tags`]): what a file's name says of its picture and source, in a
//!   fixed order: the resolution (`2160p`, from `2160p`, `4K` or `UHD`; `1080p`, `720p`,
//!   `576p`, `480p`), the dynamic range (`DV` from `DV`, `DoVi` or `Dolby Vision`; `HDR10+`;
//!   `HDR` from `HDR` or `HDR10`; `HLG`), `Remux`, `3D`. Words, whatever their case or
//!   separators; nothing else of a name counts.
//! - **Order** ([`order`]): as the user would pick, and stable: the plain version (no edition,
//!   or "Theatrical") first, then the others by their edition's name (without regard to
//!   case); among the same edition the higher resolution first, then by the file's name.
//! - **Labels** ([`labels`]): the edition, then the tags that tell the version from the
//!   film's others (those not every version has), as words: "Extended", "2160p HDR",
//!   "Director's Cut 1080p". A version with neither, or whose label another version has too,
//!   is labelled by its file's name (without its extension); one whose file's name another
//!   version has too (the same name in two folders or places) by its name and, in
//!   brackets, its folder's path past what the folders of those versions share:
//!   "Ten Lanterns (1999) (films-4k/Ten Lanterns)". The words are the names' own (an
//!   edition's usual name, a tag's, a folder's): no UI wording.

/// The resolutions, the highest first: a name's word for each, and the tag.
const RESOLUTIONS: [(&[&str], &str); 5] = [
    (&["2160p", "4k", "uhd"], "2160p"),
    (&["1080p", "1080i"], "1080p"),
    (&["720p"], "720p"),
    (&["576p", "576i"], "576p"),
    (&["480p", "480i"], "480p"),
];

/// The tags, in their order (resolution first, as [`RESOLUTIONS`]).
const ORDER: [&str; 11] = [
    "2160p", "1080p", "720p", "576p", "480p", "DV", "HDR10+", "HDR", "HLG", "Remux", "3D",
];

/// The words of a name, lower case: split at anything but a letter, a digit or `+`.
fn words(name: &str) -> Vec<String> {
    name.split(|c: char| !(c.is_alphanumeric() || c == '+'))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// What `name` (a file's name) says of its picture and source, each once, in the module's
/// order.
pub fn quality_tags(name: &str) -> Vec<&'static str> {
    let w = words(name);
    let has = |x: &str| w.iter().any(|v| v == x);
    let pair = |a: &str, b: &str| w.windows(2).any(|p| p[0] == a && p[1] == b);
    let mut tags: Vec<&'static str> = Vec::new();
    if let Some((_, tag)) = RESOLUTIONS
        .iter()
        .find(|(names, _)| names.iter().any(|n| has(n)))
    {
        tags.push(tag);
    }
    if has("dv") || has("dovi") || pair("dolby", "vision") {
        tags.push("DV");
    }
    if has("hdr10+") || has("hdr10plus") {
        tags.push("HDR10+");
    } else if has("hdr") || has("hdr10") {
        tags.push("HDR");
    }
    if has("hlg") {
        tags.push("HLG");
    }
    if w.iter().any(|v| v.starts_with("remux")) {
        tags.push("Remux");
    }
    if has("3d") || has("sbs") || has("hsbs") || has("htab") || has("mvc") {
        tags.push("3D");
    }
    tags.sort_by_key(|t| ORDER.iter().position(|o| o == t));
    tags
}

/// What [`order`] and [`labels`] know of one version: its file's name without its extension,
/// its edition, as recognised, and the folder it is in (its full path).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts<'a> {
    pub name: &'a str,
    pub edition: Option<&'a str>,
    pub folder: &'a str,
}

/// Whether an edition is the plain one: none, or "Theatrical".
fn plain(edition: Option<&str>) -> bool {
    edition.is_none_or(|e| e.eq_ignore_ascii_case("theatrical"))
}

/// The versions' indices in the module's order.
pub fn order(versions: &[Facts<'_>]) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..versions.len()).collect();
    let key = |i: &usize| {
        let v = versions[*i];
        let resolution = quality_tags(v.name)
            .first()
            .and_then(|t| ORDER.iter().position(|o| o == t))
            .filter(|&p| p < RESOLUTIONS.len())
            .unwrap_or(RESOLUTIONS.len());
        (
            !plain(v.edition),
            v.edition
                .filter(|_| !plain(v.edition))
                .map(str::to_lowercase),
            resolution,
            v.name.to_lowercase(),
            *i,
        )
    };
    idx.sort_by_cached_key(key);
    idx
}

/// Each version's label (the module's comment), in the order given.
pub fn labels(versions: &[Facts<'_>]) -> Vec<String> {
    let tags: Vec<Vec<&str>> = versions.iter().map(|v| quality_tags(v.name)).collect();
    let shared = |t: &str| tags.iter().all(|ts| ts.contains(&t));
    let mut out: Vec<String> = versions
        .iter()
        .zip(&tags)
        .map(|(v, ts)| {
            let mut parts: Vec<&str> = Vec::new();
            if let Some(e) = v.edition {
                parts.push(e);
            }
            parts.extend(ts.iter().copied().filter(|t| !shared(t)));
            parts.join(" ")
        })
        .collect();
    let taken: Vec<String> = out.clone();
    for (i, label) in out.iter_mut().enumerate() {
        let twice = taken
            .iter()
            .enumerate()
            .any(|(j, other)| j != i && other.eq_ignore_ascii_case(label));
        if label.is_empty() || twice {
            *label = versions[i].name.to_string();
        }
    }
    // the same file's name in two folders: told apart by where each is
    let named: Vec<String> = out.clone();
    for (i, label) in out.iter_mut().enumerate() {
        let same: Vec<usize> = (0..versions.len())
            .filter(|&j| named[j].eq_ignore_ascii_case(&named[i]))
            .collect();
        if same.len() < 2 {
            continue;
        }
        let parts = |k: usize| -> Vec<&str> {
            versions[k]
                .folder
                .split('/')
                .filter(|p| !p.is_empty())
                .collect()
        };
        let mine = parts(i);
        let shared = same
            .iter()
            .map(|&j| {
                mine.iter()
                    .zip(parts(j))
                    .take_while(|(a, b)| **a == *b)
                    .count()
            })
            .min()
            .unwrap_or(0);
        let rest = mine.get(shared..).unwrap_or_default().join("/");
        if !rest.is_empty() {
            *label = format!("{} ({rest})", named[i]);
        }
    }
    out
}

/// A file's name without its folders and its extension (the last `.` and what follows, when
/// it is short and has no space: `Film (2001).mkv` is `Film (2001)`).
pub fn bare_name(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.len() <= 5 && !ext.contains(' ') => stem,
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f<'a>(name: &'a str, edition: Option<&'a str>) -> Facts<'a> {
        Facts {
            name,
            edition,
            folder: "/media/videos/films",
        }
    }

    #[test]
    fn a_name_s_tags_in_their_order() {
        assert_eq!(
            quality_tags("Ten Lanterns (1999) Remux-2160p HDR10 DV TrueHD"),
            ["2160p", "DV", "HDR", "Remux"]
        );
        assert_eq!(quality_tags("ten.lanterns.1999.UHD.BluRay.x265"), ["2160p"]);
        assert_eq!(
            quality_tags("Ten Lanterns 1999 4K HDR10+ WEB-DL"),
            ["2160p", "HDR10+"]
        );
        assert_eq!(
            quality_tags("Ten Lanterns (1999) [1080p] [Dolby Vision]"),
            ["1080p", "DV"]
        );
        assert_eq!(quality_tags("Ten Lanterns 1999 720p HLG"), ["720p", "HLG"]);
        assert_eq!(
            quality_tags("Ten Lanterns (1999) 3D HSBS 1080p"),
            ["1080p", "3D"]
        );
        assert_eq!(quality_tags("Ten Lanterns (1999)"), Vec::<&str>::new());
        // a word that holds a tag isn't one
        assert_eq!(quality_tags("Hdrive 4Kings Dvorak"), Vec::<&str>::new());
    }

    #[test]
    fn the_plain_version_first_then_by_edition_then_resolution() {
        let v = [
            f("Ten Lanterns (1999) Extended 1080p", Some("Extended")),
            f("Ten Lanterns (1999) Director's Cut", Some("Director's Cut")),
            f("Ten Lanterns (1999) 1080p", None),
            f("Ten Lanterns (1999) 2160p", None),
            f("Ten Lanterns (1999) Extended 2160p", Some("Extended")),
            f("Ten Lanterns (1999) Theatrical 720p", Some("Theatrical")),
        ];
        assert_eq!(order(&v), [3, 2, 5, 1, 4, 0]);
        // stable whatever the input's order
        let rev: Vec<Facts> = v.iter().rev().copied().collect();
        let names = |vs: &[Facts], o: Vec<usize>| -> Vec<String> {
            o.into_iter().map(|i| vs[i].name.to_string()).collect()
        };
        assert_eq!(names(&v, order(&v)), names(&rev, order(&rev)));
    }

    #[test]
    fn labels_say_the_edition_and_what_tells_a_version_apart() {
        // theatrical and extended, both 1080p: the edition alone; the plain one by its name
        let v = [
            f("Ten Lanterns (1999) 1080p", None),
            f("Ten Lanterns (1999) Extended 1080p", Some("Extended")),
        ];
        assert_eq!(labels(&v), ["Ten Lanterns (1999) 1080p", "Extended"]);
        // the same edition at two resolutions: what tells them apart
        let v = [
            f("Ten Lanterns (1999) 2160p HDR Remux", None),
            f("Ten Lanterns (1999) 1080p", None),
        ];
        assert_eq!(labels(&v), ["2160p HDR Remux", "1080p"]);
        let v = [
            f(
                "Ten Lanterns (1999) Director's Cut 2160p",
                Some("Director's Cut"),
            ),
            f(
                "Ten Lanterns (1999) Director's Cut 1080p",
                Some("Director's Cut"),
            ),
            f("Ten Lanterns (1999) 2160p", None),
        ];
        assert_eq!(
            labels(&v),
            ["Director's Cut 2160p", "Director's Cut 1080p", "2160p"]
        );
        // nothing tells them apart: their names
        let v = [f("ten.lanterns.a", None), f("ten.lanterns.b", None)];
        assert_eq!(labels(&v), ["ten.lanterns.a", "ten.lanterns.b"]);
        let v = [
            f("Ten Lanterns Extended (copy)", Some("Extended")),
            f("Ten Lanterns Extended", Some("Extended")),
        ];
        assert_eq!(
            labels(&v),
            ["Ten Lanterns Extended (copy)", "Ten Lanterns Extended"]
        );
    }

    #[test]
    fn the_same_name_in_two_folders_is_told_apart_by_where_each_is() {
        let at = |name, folder| Facts {
            name,
            edition: None,
            folder,
        };
        let v = [
            at(
                "Ten Lanterns (1999)",
                "/media/network/films/Ten Lanterns (1999)",
            ),
            at(
                "Ten Lanterns (1999)",
                "/media/network/films-4k/Ten Lanterns (1999)",
            ),
        ];
        assert_eq!(
            labels(&v),
            [
                "Ten Lanterns (1999) (films/Ten Lanterns (1999))",
                "Ten Lanterns (1999) (films-4k/Ten Lanterns (1999))"
            ]
        );
        // two places: what their paths don't share
        let v = [
            at("Ten Lanterns (1999)", "/media/videos"),
            at("Ten Lanterns (1999)", "/media/network/films"),
            at("Ten Lanterns (1999) Extended", "/media/videos"),
        ];
        assert_eq!(
            labels(&v),
            [
                "Ten Lanterns (1999) (videos)",
                "Ten Lanterns (1999) (network/films)",
                "Ten Lanterns (1999) Extended"
            ]
        );
        // every label differs
        let l = labels(&v);
        assert!(
            l.iter()
                .enumerate()
                .all(|(i, a)| l.iter().skip(i + 1).all(|b| a != b))
        );
    }

    #[test]
    fn a_bare_name() {
        assert_eq!(
            bare_name("films/Ten Lanterns (1999).mkv"),
            "Ten Lanterns (1999)"
        );
        assert_eq!(
            bare_name("Ten.Lanterns.1999.1080p.mkv"),
            "Ten.Lanterns.1999.1080p"
        );
        assert_eq!(bare_name("Mr. Nobody"), "Mr. Nobody");
        assert_eq!(bare_name(".hidden"), ".hidden");
    }

    #[test]
    fn an_edition_s_usual_name() {
        use crate::recognise::edition_name;
        assert_eq!(edition_name("directors cut"), "Director's Cut");
        assert_eq!(edition_name("EXTENDED EDITION"), "Extended");
        assert_eq!(edition_name("Theatrical Cut"), "Theatrical");
        assert_eq!(edition_name("open.matte"), "Open Matte");
        assert_eq!(edition_name(" Long One "), "Long One");
    }
}
