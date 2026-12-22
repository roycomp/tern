// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What a release's name says that matters to a subtitle's timing: who made it (the group),
//! what it was made from ([`Source`]) and which cut of the film it is. The film's own names
//! (its file's, its folder's) are compared with those a subtitle was made for, here on the box;
//! they are never sent.
//!
//! Two releases of the same group, source and cut are taken for the same release: their
//! resolution or codec don't matter to the times. A name that says nothing ("Some Film (2020)")
//! is none of them, never a guess.

use crate::recognise::{PlaceKind, Recognised, recognise};

/// What a release was made from. Each has its own studio logos and frame rate, so a subtitle
/// for one is often out of time with another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Disc,
    Web,
    Tv,
    Dvd,
    /// A cinema's screen, a screener, a tape.
    Early,
}

/// A release's name, read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Release {
    /// Lower case.
    pub group: Option<String>,
    pub source: Option<Source>,
    /// A cut with other scenes than the usual one, lower case ("extended", "director's cut").
    /// A remaster or an IMAX version has the same scenes and isn't one.
    pub cut: Option<String>,
}

/// How alike two releases are, least first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Alike {
    /// The names say they are different cuts: a subtitle for one doesn't fit the other.
    OtherCut,
    /// They are made from different things, or a name doesn't say.
    Unknown,
    /// The same source and cut.
    Source,
    /// The same group, source and cut.
    Same,
}

/// The longest name read.
const MAX_NAME: usize = 300;

impl Release {
    /// What `name` (a file's, a folder's, a release's; an extension or none) says.
    pub fn read(name: &str) -> Release {
        let name: String = name.chars().take(MAX_NAME).collect();
        let name = name.trim();
        let words = words(name);
        Release {
            group: group(name),
            source: source(&words),
            cut: cut(name),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.group.is_none() && self.source.is_none() && self.cut.is_none()
    }

    /// `self`, what it doesn't say taken from `other` (a file's name, then its folder's).
    pub fn or(self, other: Release) -> Release {
        Release {
            group: self.group.or(other.group),
            source: self.source.or(other.source),
            cut: self.cut.or(other.cut),
        }
    }

    /// How alike the film's release (`self`) and one a subtitle was made for are.
    pub fn alike(&self, made_for: &Release) -> Alike {
        match (&self.cut, &made_for.cut) {
            (Some(a), Some(b)) if a != b => return Alike::OtherCut,
            // the usual cut isn't named; another one always is
            (None, Some(_)) => return Alike::OtherCut,
            // the film is a special cut and the subtitle doesn't say: it may be the usual one's
            (Some(_), None) => return Alike::Unknown,
            (Some(_), Some(_)) | (None, None) => {}
        }
        if self.source.is_none() || self.source != made_for.source {
            return Alike::Unknown;
        }
        if self.group.is_some() && self.group == made_for.group {
            Alike::Same
        } else {
            Alike::Source
        }
    }
}

/// The releases a subtitle says it was made for: its release field may name several, one a line
/// or between commas, slashes or bars; at most [`MAX_NAMED`].
pub fn named(text: &str) -> Vec<Release> {
    text.split(['\n', '\r', ',', '/', '|', ';'])
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .take(MAX_NAMED)
        .map(Release::read)
        .collect()
}

/// The most releases read from one subtitle.
pub const MAX_NAMED: usize = 12;

/// The words of a name, lower case, without an extension that is one of the words below.
fn words(name: &str) -> Vec<String> {
    let name = name
        .rsplit_once('.')
        .filter(|(_, ext)| {
            ["mkv", "mp4", "avi", "ts", "m2ts", "srt", "sub", "ass"]
                .iter()
                .any(|e| ext.eq_ignore_ascii_case(e))
        })
        .map_or(name, |(stem, _)| stem);
    name.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// The source the last word that says one says (a title may hold one of them: "The Web").
fn source(words: &[String]) -> Option<Source> {
    let mut found = None;
    for (i, w) in words.iter().enumerate() {
        let next = words.get(i + 1).map_or("", String::as_str);
        let is = match w.as_str() {
            "bluray" | "bdrip" | "brrip" | "bdremux" | "uhdbluray" | "bd25" | "bd50" | "bd66"
            | "bd100" | "hddvd" | "remux" => Some(Source::Disc),
            "blu" if next == "ray" => Some(Source::Disc),
            // "WEB-DL" is two words here
            "web" | "webdl" | "webrip" | "amzn" | "dsnp" | "hmax" | "atvp" => Some(Source::Web),
            "hdtv" | "pdtv" | "sdtv" | "tvrip" | "dsr" | "uhdtv" => Some(Source::Tv),
            "dvd" | "dvdrip" | "dvd5" | "dvd9" => Some(Source::Dvd),
            "cam" | "camrip" | "hdcam" | "telesync" | "hdts" | "telecine" | "hdtc" | "dvdscr"
            | "screener" | "vhsrip" => Some(Source::Early),
            _ => None,
        };
        // a remux says "disc" only when nothing else does: a WEB one may be called that too
        if is.is_some() && !(w == "remux" && found.is_some()) {
            found = is;
        }
    }
    found
}

/// What follows a hyphen in a release's name and isn't a group.
const NOT_GROUPS: &[&str] = &[
    // "WEB-DL", "Blu-ray", "DTS-HD", "HD-MA", "DTS-X", "WEB-Rip"
    "dl", "ray", "hd", "ma", "hdma", "x", "es", "hra", "rip", "tv", "web", "bluray", "remux", "ts",
    // a subtitle's own endings
    "hi", "sdh", "cc", "forced", "full", "srt", "sub", "subs", "synced", "sync", "fixed", "retail",
];

/// The group a name ends with: what follows a hyphen right after a word (`x264-GROUP`), its
/// letters and digits; the last that can be one.
fn group(name: &str) -> Option<String> {
    let mut end = name.len();
    while let Some(at) = name[..end].rfind('-') {
        end = at;
        // a hyphen between words ("Film - 1080p") starts no group
        if !name[..at].ends_with(|c: char| c.is_alphanumeric() || matches!(c, ']' | ')')) {
            continue;
        }
        let g: String = name[at + 1..]
            .chars()
            .take_while(|c| c.is_alphanumeric())
            .collect::<String>()
            .to_lowercase();
        // a group's name says something: a number is a year, a resolution or a range
        let size = g.chars().count();
        let language = tern_core::language::canonical(&g).is_some() && size == 2;
        let resolution = g
            .strip_suffix(['p', 'i'])
            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
        let codec = [
            "x264", "x265", "h264", "h265", "hevc", "avc", "av1", "aac", "ac3", "dts",
        ]
        .contains(&g.as_str());
        if !(2..=24).contains(&size)
            || !g.chars().any(char::is_alphabetic)
            || NOT_GROUPS.contains(&g.as_str())
            || language
            || resolution
            || codec
        {
            continue;
        }
        // a release's name has its tags before the group; a title with a hyphen
        // ("Spider-Man") has none
        return has_tags(&name[..at]).then_some(g);
    }
    None
}

/// Whether a name has a release's tags: a source, a resolution or a codec.
fn has_tags(name: &str) -> bool {
    let w = words(name);
    source(&w).is_some()
        || w.iter().any(|w| {
            matches!(
                w.as_str(),
                "2160p"
                    | "1080p"
                    | "1080i"
                    | "720p"
                    | "576p"
                    | "480p"
                    | "x264"
                    | "x265"
                    | "h264"
                    | "h265"
                    | "hevc"
                    | "avc"
                    | "av1"
                    | "xvid"
                    | "divx"
                    | "264"
                    | "265"
            )
        })
}

/// The cut a name says, by the library's own rules for editions; none for the usual one and for
/// an edition with the same scenes.
fn cut(name: &str) -> Option<String> {
    let edition = match recognise(name, PlaceKind::Films) {
        Recognised::Film(f) => f.edition?,
        Recognised::Episode(_) | Recognised::Unknown { .. } => return None,
    };
    let e = edition.to_lowercase();
    let same_scenes = [
        "theatrical",
        "remastered",
        "restored",
        "criterion",
        "imax",
        "imax enhanced",
        "open matte",
        "anniversary edition",
        "collector's edition",
        "special edition",
    ];
    (!same_scenes.contains(&e.as_str())).then_some(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(group: &str, source: Option<Source>, cut: &str) -> Release {
        let some = |s: &str| (!s.is_empty()).then(|| s.to_string());
        Release {
            group: some(group),
            source,
            cut: some(cut),
        }
    }

    #[test]
    fn a_name_s_group_source_and_cut() {
        use Source::*;
        for (name, group, source, cut) in [
            (
                "Paper.Boat.2020.1080p.BluRay.x264-GROUP.mkv",
                "group",
                Some(Disc),
                "",
            ),
            (
                "Paper.Boat.2020.1080p.BluRay.x264-GROUP",
                "group",
                Some(Disc),
                "",
            ),
            (
                "Paper Boat (2020) [Bluray-1080p][DTS 5.1][x264]-GRP.mkv",
                "grp",
                Some(Disc),
                "",
            ),
            (
                "Paper.Boat.2020.EXTENDED.2160p.AMZN.WEB-DL.DDP5.1.H.265-Abc12.mkv",
                "abc12",
                Some(Web),
                "extended",
            ),
            (
                "Paper.Boat.2020.1080p.WEB-DL.DDP5.1.H.264.mkv",
                "",
                Some(Web),
                "",
            ),
            (
                "Paper.Boat.2020.Directors.Cut.720p.Blu-ray.DTS-HD.MA.5.1.mkv",
                "",
                Some(Disc),
                "director's cut",
            ),
            (
                "Paper.Boat.2020.Remastered.720p.BRRip.XviD-GRP[tag]",
                "grp",
                Some(Disc),
                "",
            ),
            ("Show.S01E02.720p.HDTV.x264-GRP.en.srt", "grp", Some(Tv), ""),
            (
                "Show.S01E02.720p.HDTV.x264-GRP.en-sdh.srt",
                "grp",
                Some(Tv),
                "",
            ),
            ("paper.boat.2020.dvdrip.xvid-grp", "grp", Some(Dvd), ""),
            (
                "Paper.Boat.2020.1080p.UHD.BluRay.REMUX.HEVC-GRP",
                "grp",
                Some(Disc),
                "",
            ),
            ("Paper.Boat.2020.1080p.WEB.REMUX-GRP", "grp", Some(Web), ""),
            // names that say nothing
            ("Paper Boat (2020).mkv", "", None, ""),
            ("Spider-Kite (2020).mkv", "", None, ""),
            ("Paper Boat - 1080p.mkv", "", None, ""),
            ("Paper Boat (2020) Bluray-1080p.mkv", "", Some(Disc), ""),
            ("1917-2020", "", None, ""),
            ("BluRay", "", Some(Disc), ""),
            ("", "", None, ""),
            ("-", "", None, ""),
            ("---", "", None, ""),
        ] {
            assert_eq!(Release::read(name), r(group, source, cut), "{name}");
        }
        // a word of the title isn't the source when a tag says another
        assert_eq!(
            Release::read("Under.the.Web.2006.1080p.BluRay.x264-GRP").source,
            Some(Disc)
        );
        // any text is read without a panic, cut at a character
        for odd in ["é-é-é", "🎬-🎬x264-🎬", "x264-\u{0}a", "a-", "-a"] {
            let _ = Release::read(odd);
            let _ = Release::read(&odd.repeat(200));
        }
    }

    #[test]
    fn how_alike_two_releases_are() {
        let film = Release::read("Paper.Boat.2020.1080p.BluRay.x264-GRP.mkv");
        let to = |n: &str| film.alike(&Release::read(n));
        assert_eq!(to("Paper.Boat.2020.720p.BluRay.x264-GRP"), Alike::Same);
        assert_eq!(to("Paper.Boat.2020.720p.BluRay.x264-OTHER"), Alike::Source);
        assert_eq!(to("Paper.Boat.2020.1080p.WEB-DL.H264-GRP"), Alike::Unknown);
        assert_eq!(to("Paper Boat 2020"), Alike::Unknown);
        assert_eq!(
            to("Paper.Boat.2020.EXTENDED.1080p.BluRay.x264-GRP"),
            Alike::OtherCut
        );
        // the film is another cut: only one that says the same is alike
        let long = Release::read("Paper.Boat.2020.EXTENDED.1080p.BluRay.x264-GRP.mkv");
        let to = |n: &str| long.alike(&Release::read(n));
        assert_eq!(to("Paper.Boat.2020.Extended.720p.BluRay-GRP"), Alike::Same);
        assert_eq!(to("Paper.Boat.2020.720p.BluRay.x264-GRP"), Alike::Unknown);
        assert_eq!(
            to("Paper.Boat.2020.Directors.Cut.720p.BluRay.x264-GRP"),
            Alike::OtherCut
        );
        // a name that says nothing is like no other, itself included
        let bare = Release::read("Paper Boat (2020).mkv");
        assert_eq!(bare.alike(&bare), Alike::Unknown);
        assert!(Alike::Same > Alike::Source && Alike::Unknown > Alike::OtherCut);
    }

    #[test]
    fn a_file_s_name_is_filled_in_from_its_folder_s() {
        let file = Release::read("paper.boat.mkv");
        let folder = Release::read("Paper.Boat.2020.1080p.BluRay.x264-GRP");
        assert!(file.is_empty());
        assert_eq!(file.or(folder.clone()), folder);
    }

    #[test]
    fn several_releases_in_one_field() {
        let all =
            named("Paper.Boat.2020.720p.BluRay.x264-ONE\r\nPaper.Boat.2020.WEB-DL.x264-TWO, HDTV");
        assert_eq!(
            all,
            [
                r("one", Some(Source::Disc), ""),
                r("two", Some(Source::Web), ""),
                r("", Some(Source::Tv), ""),
            ]
        );
        assert_eq!(named(&"a,".repeat(500)).len(), MAX_NAMED);
        assert!(named(" , \n").is_empty());
    }
}
