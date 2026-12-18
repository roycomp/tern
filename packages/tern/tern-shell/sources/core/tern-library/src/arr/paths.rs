// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! An instance's paths on the box (ADR-0016, "What an event does"): Radarr and Sonarr name
//! their files by their own paths (`/data/media/films/A Film (2020)/a-film.mkv`, in a
//! container, or a Windows drive's), which the box reaches through a share mounted
//! somewhere else. The two meet at the last components: a file's folder and its name, and
//! the folders above them as far as the share goes.
//!
//! - [`learn`]: the place, and how deep in it, where the path's last components (at least
//!   the folder and the file) are found, read-only (`exists`: the caller's `stat` or
//!   listing): the [`Mapping`] of the instance's prefix to the box's. Several places that fit
//!   equally are no answer.
//! - [`Mapping::to_box`] and [`Mapping::to_instance`]: the path the other way, kept per
//!   instance and checked again at each use (the file there, or the library's row there).
//! - [`tail`]: the last components as the library keeps a file's path (bytes, `/`), for a
//!   deleted file, which can't be found on the share any more, to be found among the
//!   library's rows.
//!
//! A path with a `.` or `..` component, or none at all, is none. Nothing here touches the
//! file system itself. A mapping's `Debug` gives no path.

use std::path::{Path, PathBuf};

/// The components of an instance's path: split at `/` and `\`, empty ones (and a Windows
/// drive's `C:`) left out; none with a `.` or `..`.
pub fn parts(path: &str) -> Option<Vec<&str>> {
    let mut out: Vec<&str> = Vec::new();
    for (i, c) in path.split(['/', '\\']).enumerate() {
        if c.is_empty() {
            continue;
        }
        if c == "." || c == ".." {
            return None;
        }
        // a drive's letter
        if i == 0 && c.len() == 2 && c.ends_with(':') {
            continue;
        }
        out.push(c);
    }
    (!out.is_empty()).then_some(out)
}

/// The last `k` components of `path`, joined by `/` as the library keeps a path in a place.
pub fn tail(path: &str, k: usize) -> Option<Vec<u8>> {
    let p = parts(path)?;
    if k == 0 || k > p.len() {
        return None;
    }
    Some(p[p.len() - k..].join("/").into_bytes())
}

/// How many components `path` has.
pub fn depth(path: &str) -> usize {
    parts(path).map_or(0, |p| p.len())
}

/// An instance's prefix (its components) and the box's folder it is (the module's comment).
#[derive(Clone, PartialEq, Eq)]
pub struct Mapping {
    pub from: Vec<String>,
    pub to: PathBuf,
}

impl std::fmt::Debug for Mapping {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Mapping {{ depth: {} }}", self.from.len())
    }
}

impl Mapping {
    /// The box's path of the instance's `path`, if it is the prefix or below it.
    pub fn to_box(&self, path: &str) -> Option<PathBuf> {
        let p = parts(path)?;
        if p.len() < self.from.len() || p.iter().zip(&self.from).any(|(a, b)| a != b) {
            return None;
        }
        let mut out = self.to.clone();
        for c in &p[self.from.len()..] {
            out.push(c);
        }
        Some(out)
    }

    /// The instance's components of the box's `path`, if it is below the box's folder.
    pub fn to_instance(&self, path: &Path) -> Option<Vec<String>> {
        let rest = path.strip_prefix(&self.to).ok()?;
        let mut out = self.from.clone();
        for c in rest.components() {
            out.push(c.as_os_str().to_str()?.to_string());
        }
        Some(out)
    }
}

/// Whether the instance's path `inner` (components) is at or below `outer` (a path).
pub fn below(inner: &[String], outer: &str) -> bool {
    parts(outer).is_some_and(|o| o.len() <= inner.len() && o.iter().zip(inner).all(|(a, b)| a == b))
}

/// The most places times depths [`learn`] tries.
pub const MAX_PROBES: usize = 64;

/// Where the instance's `path` is on the box: the shallowest depth (from `min_tail` last
/// components up) at which exactly one of `places` has them (`exists`), as a [`Mapping`].
/// None when no place has them, when two do at that depth, or past [`MAX_PROBES`] tries.
pub fn learn(
    path: &str,
    places: &[PathBuf],
    min_tail: usize,
    exists: &mut dyn FnMut(&Path) -> bool,
) -> Option<Mapping> {
    let p = parts(path)?;
    let mut probes = 0;
    for k in min_tail.max(1)..=p.len() {
        let mut found: Option<&PathBuf> = None;
        for place in places {
            probes += 1;
            if probes > MAX_PROBES {
                return None;
            }
            let mut candidate = place.clone();
            for c in &p[p.len() - k..] {
                candidate.push(c);
            }
            if exists(&candidate) {
                if found.is_some() {
                    return None;
                }
                found = Some(place);
            }
        }
        if let Some(place) = found {
            return Some(Mapping {
                from: p[..p.len() - k].iter().map(|c| c.to_string()).collect(),
                to: place.clone(),
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_instance_s_path_splits_at_either_separator() {
        assert_eq!(
            parts("/data/films/A Film (2020)/a.mkv"),
            Some(vec!["data", "films", "A Film (2020)", "a.mkv"])
        );
        assert_eq!(
            parts("D:\\Films\\A Film (2020)\\a.mkv"),
            Some(vec!["Films", "A Film (2020)", "a.mkv"])
        );
        assert_eq!(parts("/data/../etc/x"), None);
        assert_eq!(parts("/"), None);
        assert_eq!(tail("/data/films/F/a.mkv", 2), Some(b"F/a.mkv".to_vec()));
        assert_eq!(tail("/a.mkv", 2), None);
    }

    #[test]
    fn a_mapping_is_learnt_at_the_shallowest_depth_one_place_has() {
        let places = vec![
            PathBuf::from("/media/network/nas"),
            PathBuf::from("/media/network/other"),
        ];
        let there = PathBuf::from("/media/network/nas/films/A Film (2020)/a.mkv");
        let mut tried = Vec::new();
        let m = learn(
            "/data/films/A Film (2020)/a.mkv",
            &places,
            2,
            &mut |p: &Path| {
                tried.push(p.to_path_buf());
                p == there
            },
        )
        .expect("found at depth 3");
        assert_eq!(m.from, vec!["data".to_string()]);
        assert_eq!(m.to, places[0]);
        assert_eq!(tried.len(), 4, "both places at depths 2 and 3");
        assert_eq!(
            m.to_box("/data/films/B/b.mkv"),
            Some(PathBuf::from("/media/network/nas/films/B/b.mkv"))
        );
        assert_eq!(m.to_box("/elsewhere/films/B/b.mkv"), None);
        assert_eq!(
            m.to_box("/data"),
            Some(places[0].clone()),
            "the prefix itself"
        );
        assert_eq!(m.to_box("/"), None);
        assert_eq!(
            m.to_instance(Path::new("/media/network/nas/films/B/b.mkv")),
            Some(vec![
                "data".into(),
                "films".into(),
                "B".into(),
                "b.mkv".into()
            ])
        );
        assert_eq!(m.to_instance(Path::new("/media/network/other/x")), None);
        assert!(below(&m.to_instance(&there).expect("below"), "/data/films"));
        assert!(!below(&m.to_instance(&there).expect("below"), "/data/tv"));
        assert_eq!(format!("{m:?}"), "Mapping { depth: 1 }", "no path said");
    }

    #[test]
    fn two_places_alike_or_none_teach_nothing() {
        let places = vec![PathBuf::from("/m/a"), PathBuf::from("/m/b")];
        assert_eq!(learn("/data/F/f.mkv", &places, 2, &mut |_| true), None);
        assert_eq!(learn("/data/F/f.mkv", &places, 2, &mut |_| false), None);
        // the probes are bounded
        let many: Vec<PathBuf> = (0..100).map(|i| PathBuf::from(format!("/m/{i}"))).collect();
        let mut n = 0;
        assert_eq!(
            learn("/a/b/c/d/e/F/f.mkv", &many, 2, &mut |_| {
                n += 1;
                false
            }),
            None
        );
        assert!(n <= MAX_PROBES);
    }
}
