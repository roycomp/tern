// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What a file is, from its path in a place: a [`Film`], an [`Episode`], or [`Unknown`]
//! (docs/decisions/0013-the-library.md, point 4). Rules, not patterns a user edits; pure
//! functions of the path (relative to the place, `/` between folders) and the place's
//! [`PlaceKind`]. A file that can't be recognised stays in the library under its own name.
//!
//! The order:
//!
//! 1. **Ids and editions in a name** are taken out first, in any of the three conventions:
//!    `[tmdbid-680]`, `{tmdb-680}`, `(tmdb-680)`, `[tmdb=680]`, the same for `imdb` (`tt` and
//!    digits) and `tvdb`, and `{edition-…}` / `[edition=…]`; key case-insensitive, `id`
//!    optional, `-` or `=`; the last of a repeated key wins. One that doesn't parse stays text.
//! 2. **Episodes** (not in a place said to hold films), the folder layout first: a season
//!    folder (`Season 1`, `Series 2`, `S03`, `Specials` = season 0, and `Staffel`, `Saison`,
//!    `Temporada`) gives the season and, from the folder above it, the show (title, year,
//!    ids). Then the file's name, the first rule that matches winning:
//!    `S01E02` (separators ` ._x-` between the two, `EP` too); in a TV context (a season
//!    folder, or a place said to hold shows) `E02` / `EP02` / `Episode 2`; a date
//!    (`2021.03.14`, `2021-03-14`, `03.14.2021`); `1x02`; in a TV context `Part 2` / `Pt. VI`
//!    and `special`; in a season folder a leading number (`03 - Title`) or a ` - 03`. After
//!    the first number more follow: `E01E02`, `x02`, `_02` add one; `-E03` and `-03` run to
//!    it (`S01E01-E03` is 1, 2, 3). A file's own season wins over its folder's. The show
//!    comes from the season folder's parent, else the name before the match, else the
//!    file's folder; with none, the file is unknown. The words after the match, up to the
//!    first release tag, are a title hint.
//!    Not guessed: a bare three-digit number (`103` as S1E03, which eats titles such as
//!    "Station 911"), and absolute numbering (`Show - 137`): a per-show choice for later, so
//!    such a file is unknown until then.
//! 3. **Films**: the file's own name when it carries a year; else its folder's when that
//!    carries a year or an id (one film per folder, `Title (Year)/movie.mkv`); else the
//!    file's name. A folder `CD1`, `Disc 2`, `Part 1` gives the part, and the folder above it
//!    is the film's. In the name: leading `[group]` tags dropped; cut at the **last**
//!    plausible year (1900-2099, with title before it: "1898 (2016)", "Orbit Station 2049
//!    (2019)" keep their numbers); without one, at the first release tag (resolution, source,
//!    codec, audio, HDR, `[…]`) or part marker. `.` and `_` are spaces when the name has
//!    none (a name with spaces keeps `Mr.`). An edition comes from an `edition` tag (Plex's
//!    `{edition-…}`; a known name in it given as usual, [`edition_name`]), a ` - Director's
//!    Cut` after the year, a known one among the tags, whatever its case (`EXTENDED`,
//!    `Unrated`, `(Final Cut)`, `Open.Matte`, `Redux`, `IMAX Enhanced`, …: `edition_at`'s
//!    list); a part from `cd1`, `dvd2`, `part3`, `pt4`, `disc1`, `disk2`, or a
//!    letter a-d after those words.
//!    A **list or track number** leading the file's name (`1. `, `01 - `, `03) `: at most
//!    three digits, then `.`, `-`, `–`, `)` or `_`, then a space; [`leading_index`]) is an
//!    index, never the title's: it goes, and in a folder the folder names the film (its
//!    title, year and ids) unless the file's own name carries a year. A title's own number
//!    stays (`10 Cloverfield Way`, `3-Iron Gate`, `1898`, the dotted `10.Lane.2016`). In a TV
//!    context such a number is the episode's (step 2: a season folder, or in a place said to
//!    hold shows, a show's folder).
//! 4. Otherwise **unknown**, under the file's name without its extension.
//!
//! [`is_excluded`] keeps what isn't a title out of the library: extras folders (`Extras`,
//! `Featurettes`, `Behind the Scenes`, `Trailers`, `Sample`, `Subs`, …; `Shorts`, `Clips`,
//! `Other`, `Scenes` only inside another folder), disc structures (`VIDEO_TS`, `BDMV`: a disc
//! folder isn't a playable file), a folder inside a title's whose name ends as an extras
//! folder does ("Show S04 Extras", "Hidden Extras", "Bonus Features"), NAS housekeeping (`@eaDir`, `#recycle`, `$RECYCLE.BIN`),
//! files ending `-trailer`, `-featurette` (and Jellyfin's other extras suffixes). A file with
//! `sample` as a word in its name ([`has_sample_word`]) is a sample only beside a video at least
//! 20 times its size, which the scanner, knowing the sizes, decides (`scan::SAMPLE_SHARE`); a
//! folder named `Sample` is kept out whole. So "The Sample Collector (2010)" is a film.
//!
//! Learned from (knowledge only, no code): Jellyfin's naming documentation (movies, shows,
//! identifiers), Kodi's default rules as described in docs/logs/2026-12-15-library-research.md,
//! section D.

/// (2: a list or track number leading a film's name is an index, not its title's. 3: more
/// editions known, and an `edition` tag's known names given as usual: `{edition-directors
/// cut}` is "Director's Cut".)
///
/// The rules' version, kept beside each file's result: a file recognised by older rules is
/// recognised again at the next scan.
pub const RULES: i64 = 3;

/// What a place holds: its content decides ([`PlaceKind::Auto`]), or the user said.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaceKind {
    #[default]
    Auto,
    Films,
    Shows,
}

impl PlaceKind {
    /// The number the store keeps.
    pub fn code(self) -> i64 {
        match self {
            PlaceKind::Auto => 0,
            PlaceKind::Films => 1,
            PlaceKind::Shows => 2,
        }
    }

    /// From the store's number; an unknown one is `Auto`.
    pub fn from_code(code: i64) -> PlaceKind {
        match code {
            1 => PlaceKind::Films,
            2 => PlaceKind::Shows,
            _ => PlaceKind::Auto,
        }
    }
}

/// Ids found in a name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ids {
    pub tmdb: Option<u32>,
    /// `tt` and digits, lower case.
    pub imdb: Option<String>,
    pub tvdb: Option<u32>,
}

impl Ids {
    pub fn is_empty(&self) -> bool {
        self.tmdb.is_none() && self.imdb.is_none() && self.tvdb.is_none()
    }

    /// Each of `self`'s, else `other`'s.
    fn or(self, other: Ids) -> Ids {
        Ids {
            tmdb: self.tmdb.or(other.tmdb),
            imdb: self.imdb.or(other.imdb),
            tvdb: self.tvdb.or(other.tvdb),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Film {
    pub title: String,
    pub year: Option<u16>,
    pub edition: Option<String>,
    pub part: Option<u8>,
    pub ids: Ids,
}

/// A day, as named in a date-based episode's file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

impl Date {
    /// `YYYY-MM-DD`.
    pub fn iso(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// From `YYYY-MM-DD`.
    pub fn from_iso(s: &str) -> Option<Date> {
        let mut it = s.split('-');
        let (y, m, d) = (it.next()?, it.next()?, it.next()?);
        if it.next().is_some() {
            return None;
        }
        date(y.parse().ok()?, m.parse().ok()?, d.parse().ok()?)
    }

    /// The days from 1970-01-01 to it (the proleptic Gregorian calendar;
    /// `crate::explore::civil`'s other way).
    pub fn days(&self) -> i64 {
        // years from March, so that a leap day is a year's last
        let m = i64::from(self.month);
        let y = i64::from(self.year) - i64::from(m <= 2);
        let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(self.day) - 1;
        y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + doy - 719_468
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Episode {
    pub show: String,
    /// The show's year, from its folder or name ("Show (2005)").
    pub year: Option<u16>,
    /// `None` when nothing says (a date-based file, `E05` in a place of shows).
    pub season: Option<u16>,
    /// One or more (a multi-episode file); none for a date or an unnumbered file.
    pub episodes: Vec<u16>,
    pub title_hint: Option<String>,
    pub date: Option<Date>,
    /// The show's ids (its folder's, else the file's).
    pub ids: Ids,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Recognised {
    Film(Film),
    Episode(Episode),
    /// Not recognised: its name is the file's, without the extension.
    Unknown {
        name: String,
    },
}

// ---- exclusions ----

/// Folders that hold no titles, anywhere.
const EXCLUDED_DIRS: &[&str] = &[
    "extras",
    "featurettes",
    "behind the scenes",
    "deleted scenes",
    "interviews",
    "trailers",
    "sample",
    "samples",
    "subs",
    "subtitles",
    "proof",
    "video_ts",
    "bdmv",
    "audio_ts",
    "@eadir",
    "#recycle",
    "#snapshot",
    "$recycle.bin",
    "lost+found",
    "system volume information",
];

/// Folders that hold extras when inside another folder (a title's); at a place's top they
/// may be a user's own grouping ("Shorts").
const NESTED_EXCLUDED_DIRS: &[&str] = &[
    "clips",
    "other",
    "others",
    "scenes",
    "shorts",
    "featurette",
    "trailer",
    "extra",
    "bonus",
];

/// Name endings of extras, after a `-` (Jellyfin's suffixes); `trailer` also after `.` and
/// `_`. (`-sample` is a sample's word, which the sizes decide: [`has_sample_word`].)
const EXTRA_SUFFIXES: &[&str] = &[
    "trailer",
    "scene",
    "clip",
    "interview",
    "behindthescenes",
    "deleted",
    "deletedscene",
    "featurette",
    "short",
    "other",
    "extra",
];

/// Whether the folder `name`, `depth` folders below the place's top (0: in the top), holds
/// nothing for the library.
pub fn is_excluded_dir(name: &str, depth: usize) -> bool {
    let l = name.trim().to_lowercase();
    l.starts_with('.')
        || EXCLUDED_DIRS.contains(&l.as_str())
        || (depth > 0 && NESTED_EXCLUDED_DIRS.contains(&l.as_str()))
        || (depth > 0 && ends_as_extras(&l))
}

/// The words a title's extras folder ends with ("Show S04 Extras", "Hidden Extras", "Film
/// Bonus Features"), in lower case.
const EXTRAS_ENDINGS: &[&str] = &[
    "extras",
    "featurettes",
    "bonus",
    "bonus features",
    "bonus material",
    "special features",
    "deleted scenes",
    "behind the scenes",
];

/// Whether the lower-case folder name `l` ends as an extras folder does.
/// Only inside another folder (a title's): everything under it is kept out.
fn ends_as_extras(l: &str) -> bool {
    let words: Vec<&str> = l
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    EXTRAS_ENDINGS.iter().any(|e| {
        let end: Vec<&str> = e.split(' ').collect();
        words.ends_with(&end)
    })
}

/// The titles (and years) the folders above the file at `rel` name, the nearest first, at
/// most three: other names the matcher may try for the file's title (a library manager's
/// folder is often cleaner than a release's file name). Season, part and excluded folders
/// say nothing.
pub fn folder_titles(rel: &str) -> Vec<(String, Option<u16>)> {
    let parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty()).collect();
    let Some((_, folders)) = parts.split_last() else {
        return Vec::new();
    };
    let mut out: Vec<(String, Option<u16>)> = Vec::new();
    for f in folders.iter().rev() {
        if season_folder(f).is_some() || part_folder(f).is_some() {
            continue;
        }
        let n = parse_name(f);
        if !n.title.is_empty() && !out.iter().any(|(t, _)| *t == n.title) {
            out.push((n.title, n.year));
        }
        if out.len() == 3 {
            break;
        }
    }
    out
}

/// Whether the file `name` is an extra (or hidden).
pub fn is_excluded_file(name: &str) -> bool {
    if name.starts_with('.') {
        return true;
    }
    let stem = strip_extension(name).to_lowercase();
    for s in EXTRA_SUFFIXES {
        if let Some(head) = stem.strip_suffix(s) {
            let seps: &[char] = if *s == "trailer" {
                &['-', '.', '_']
            } else {
                &['-']
            };
            if head.ends_with(seps) {
                return true;
            }
        }
    }
    false
}

/// Whether the file `name` has `sample` as a word of its own (`x.sample.mkv`, `x-sample.mkv`,
/// "The Sample Collector"; not "Samples of Rain"): a sample if it is also small beside the
/// largest video in its folder, which only the scanner knows (`scan::SAMPLE_SHARE`).
pub fn has_sample_word(name: &str) -> bool {
    strip_extension(name)
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| w == "sample")
}

/// Whether the file at `rel` (relative to its place) is kept out of the library.
pub fn is_excluded(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty()).collect();
    let Some((file, folders)) = parts.split_last() else {
        return true;
    };
    folders
        .iter()
        .enumerate()
        .any(|(depth, f)| is_excluded_dir(f, depth))
        || is_excluded_file(file)
}

// ---- tokens ----

/// A word of a name, or a bracketed group (`bracket` its opening character, `text` what's
/// inside).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Tok {
    text: String,
    bracket: Option<char>,
}

impl Tok {
    fn word(text: &str) -> Tok {
        Tok {
            text: text.to_string(),
            bracket: None,
        }
    }

    fn lower(&self) -> String {
        self.text.to_lowercase()
    }

    fn is_dash(&self) -> bool {
        self.bracket.is_none() && self.text.chars().all(|c| matches!(c, '-' | '–' | '—'))
    }
}

fn strip_extension(name: &str) -> &str {
    match name.rfind('.') {
        Some(i)
            if i > 0
                && name.len() - i <= 6
                && name[i + 1..].chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            &name[..i]
        }
        _ => name,
    }
}

fn year_of(s: &str) -> Option<u16> {
    if s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()) {
        let y: u16 = s.parse().ok()?;
        (1900..=2099).contains(&y).then_some(y)
    } else {
        None
    }
}

fn tok_year(t: &Tok) -> Option<u16> {
    match t.bracket {
        None | Some('(') | Some('[') => year_of(&t.text),
        _ => None,
    }
}

/// The name's words and groups. `spaced`: the whole name has spaces, so `.` is part of a
/// word unless the word splits into a year or a release tag.
fn tokens(s: &str) -> Vec<Tok> {
    let spaced = s.contains(' ');
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let close = match c {
            '(' => Some(')'),
            '[' => Some(']'),
            '{' => Some('}'),
            _ => None,
        };
        if let Some(close) = close {
            if let Some(j) = chars[i + 1..].iter().position(|&x| x == close) {
                plain_words(&buf, spaced, &mut out);
                buf.clear();
                let inner: String = chars[i + 1..i + 1 + j].iter().collect();
                let inner = inner.trim();
                if !inner.is_empty() {
                    out.push(Tok {
                        text: inner.to_string(),
                        bracket: Some(c),
                    });
                }
                i += j + 2;
                continue;
            }
            buf.push(' ');
        } else if matches!(c, ')' | ']' | '}') {
            buf.push(' ');
        } else {
            buf.push(c);
        }
        i += 1;
    }
    plain_words(&buf, spaced, &mut out);
    out
}

fn plain_words(s: &str, spaced: bool, out: &mut Vec<Tok>) {
    for w in s.split(|c: char| c.is_whitespace() || c == '_' || (!spaced && c == '.')) {
        if w.is_empty() {
            continue;
        }
        if spaced && w.contains('.') {
            let pieces: Vec<&str> = w.split('.').filter(|p| !p.is_empty()).collect();
            if pieces.len() > 1
                && pieces
                    .iter()
                    .any(|p| year_of(p).is_some() || is_tag_word(&p.to_lowercase()))
            {
                out.extend(pieces.into_iter().map(Tok::word));
                continue;
            }
        }
        out.push(Tok::word(w));
    }
}

/// Release tags, lower case: what follows a title in a release's name.
const TAGS: &[&str] = &[
    "4k",
    "8k",
    "uhd",
    "bluray",
    "blu-ray",
    "bdrip",
    "brrip",
    "bdremux",
    "remux",
    "web-dl",
    "webdl",
    "webrip",
    "web-rip",
    "hdtv",
    "pdtv",
    "dvdrip",
    "dvdscr",
    "hdrip",
    "hddvd",
    "x264",
    "x265",
    "h264",
    "h265",
    "h.264",
    "h.265",
    "hevc",
    "avc",
    "xvid",
    "divx",
    "av1",
    "vp9",
    "10bit",
    "8bit",
    "ac3",
    "eac3",
    "dts",
    "dts-hd",
    "dtshd",
    "truehd",
    "atmos",
    "ddp",
    "aac",
    "flac",
    "opus",
    "hdr",
    "hdr10",
    "hdr10+",
    "hdr10plus",
    "dv",
    "dovi",
    "sdr",
    "proper",
    "repack",
    "rerip",
    "internal",
    "limited",
    "extended",
    "unrated",
    "uncut",
    "remastered",
    "theatrical",
    "imax",
    "criterion",
    "amzn",
    "dsnp",
    "hmax",
    "atvp",
    "subbed",
    "dubbed",
];

/// Prefixes of release tags with a number or a group after them (`ddp5`, `x264-GRP`).
const TAG_PREFIXES: &[&str] = &[
    "x264", "x265", "h264", "h265", "h.26", "hevc", "ddp", "dd5", "dd2", "dd7", "aac2", "aac5",
    "dts-", "truehd", "atmos", "hdr10", "10bit", "webrip", "web-dl", "bluray", "remux",
];

fn is_tag_word(w: &str) -> bool {
    if TAGS.contains(&w) || TAG_PREFIXES.iter().any(|p| w.starts_with(p)) {
        return true;
    }
    // a resolution: 480p, 1080i, 2160p
    let digits = w.trim_end_matches(['p', 'i']);
    w.len() == digits.len() + 1
        && (3..=4).contains(&digits.len())
        && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Whether the token at `i` starts the release tags.
fn is_tag(toks: &[Tok], i: usize) -> bool {
    let t = &toks[i];
    match t.bracket {
        Some('[') => tok_year(t).is_none(),
        Some('(') => is_tag_word(&t.lower()),
        Some(_) => false,
        None => {
            let l = t.lower();
            is_tag_word(&l)
                || (matches!(l.as_str(), "director's" | "directors")
                    && toks.get(i + 1).is_some_and(|n| n.lower() == "cut"))
        }
    }
}

/// A known edition starting at `i`: its usual name and how many tokens it takes.
fn edition_at(toks: &[Tok], i: usize) -> Option<(String, usize)> {
    let w = |k: usize| {
        toks.get(i + k)
            .filter(|t| t.bracket.is_none())
            .map(Tok::lower)
            .unwrap_or_default()
    };
    let (a, b) = (w(0), w(1));
    let tail = |name: &str, takes: &[&str]| {
        let n = if takes.contains(&b.as_str()) { 2 } else { 1 };
        Some((name.to_string(), n))
    };
    let two = |name: &str| Some((name.to_string(), 2));
    let cut = matches!(b.as_str(), "cut" | "version");
    match a.as_str() {
        "director's" | "directors" if b == "cut" => two("Director's Cut"),
        "director's" | "directors" if b == "edition" => two("Director's Edition"),
        // "Extended Director's Cut": one name, three words
        "extended" if matches!(b.as_str(), "director's" | "directors") && w(2) == "cut" => {
            Some(("Extended Director's Cut".to_string(), 3))
        }
        "extended" => tail("Extended", &["edition", "cut", "version"]),
        "theatrical" => tail("Theatrical", &["edition", "cut", "version"]),
        "unrated" => tail("Unrated", &["edition", "cut", "version"]),
        "uncut" => tail("Uncut", &["edition", "version"]),
        "uncensored" => tail("Uncensored", &["edition", "cut", "version"]),
        "remastered" | "remaster" => tail("Remastered", &["edition", "version"]),
        "restored" => tail("Restored", &["edition", "version"]),
        "imax" if b == "enhanced" => two("IMAX Enhanced"),
        "imax" => tail("IMAX", &["edition", "version"]),
        "criterion" => tail("Criterion", &["edition", "collection"]),
        "redux" => tail("Redux", &["edition", "version"]),
        "workprint" => tail("Workprint", &["edition", "version"]),
        "despecialized" => tail("Despecialized", &["edition", "version"]),
        "open" if b == "matte" => two("Open Matte"),
        "final" if b == "cut" => two("Final Cut"),
        "rogue" if b == "cut" => two("Rogue Cut"),
        "assembly" if b == "cut" => two("Assembly Cut"),
        "producer's" | "producers" if b == "cut" => two("Producer's Cut"),
        "international" if cut => two("International Cut"),
        "alternate" | "alternative" if cut => two("Alternate Cut"),
        "ultimate" if matches!(b.as_str(), "edition" | "cut") => two("Ultimate"),
        "special" if b == "edition" => two("Special Edition"),
        "anniversary" if b == "edition" => two("Anniversary Edition"),
        "collector's" | "collectors" if b == "edition" => two("Collector's Edition"),
        _ => None,
    }
}

/// An edition's usual name when `text` is wholly a known one, whatever its case or
/// separators (`directors.cut`, `EXTENDED EDITION`); else `text` as it is, trimmed.
pub fn edition_name(text: &str) -> String {
    let toks = tokens(text);
    match edition_at(&toks, 0) {
        Some((name, n)) if n == toks.len() => name,
        _ => text.trim().to_string(),
    }
}

/// An edition named in a `(…)` group: a known one, or one that says it is
/// (`(Collector's Cut)`).
fn group_edition(inner: &str) -> Option<String> {
    let toks = tokens(inner);
    if let Some((name, n)) = edition_at(&toks, 0)
        && n == toks.len()
    {
        return Some(name);
    }
    toks.iter()
        .any(|t| matches!(t.lower().as_str(), "cut" | "edition" | "version"))
        .then(|| inner.trim().to_string())
}

/// A part marker at `i` (`cd1`, `part 2`, `pt.3`, `disc-4`, `cdb`): the part and how many
/// tokens it takes.
fn part_at(toks: &[Tok], i: usize) -> Option<(u8, usize)> {
    let t = toks.get(i)?;
    if t.bracket == Some('(') {
        let inner = tokens(&t.text);
        return match part_at(&inner, 0) {
            Some((n, k)) if k == inner.len() => Some((n, 1)),
            _ => None,
        };
    }
    if t.bracket.is_some() {
        return None;
    }
    let l = t.lower();
    for p in ["part", "disc", "disk", "dvd", "cd", "pt"] {
        let Some(rest) = l.strip_prefix(p) else {
            continue;
        };
        let rest = rest.trim_start_matches(['-', '.']);
        let letters = p != "pt";
        if rest.is_empty() {
            let next = toks.get(i + 1).filter(|n| n.bracket.is_none())?;
            return part_number(&next.lower(), letters).map(|n| (n, 2));
        }
        if let Some(n) = part_number(rest, letters) {
            return Some((n, 1));
        }
    }
    None
}

fn part_number(s: &str, letters: bool) -> Option<u8> {
    if (1..=2).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()) {
        return s.parse().ok().filter(|&n| n > 0);
    }
    match s {
        "a" if letters => Some(1),
        "b" if letters => Some(2),
        "c" if letters => Some(3),
        "d" if letters => Some(4),
        _ => None,
    }
}

/// The words joined as a title: `(…)` groups kept, other groups dropped, dashes at either end
/// and stray punctuation at the end trimmed.
fn join_title(toks: &[Tok]) -> String {
    let mut words: Vec<String> = toks
        .iter()
        .filter_map(|t| match t.bracket {
            None => Some(t.text.clone()),
            Some('(') => Some(format!("({})", t.text)),
            Some(_) => None,
        })
        .collect();
    while words.first().is_some_and(|w| Tok::word(w).is_dash()) {
        words.remove(0);
    }
    while words.last().is_some_and(|w| Tok::word(w).is_dash()) {
        words.pop();
    }
    words
        .join(" ")
        .trim_end_matches([' ', ',', ';', ':', '-'])
        .to_string()
}

/// Leading `[group]` tags (not a year), and dashes after them.
fn strip_leading_groups(toks: &mut Vec<Tok>) {
    let n = toks
        .iter()
        .take_while(|t| (t.bracket == Some('[') && tok_year(t).is_none()) || t.is_dash())
        .count();
    toks.drain(..n);
}

// ---- tags with ids ----

/// The name with its id and edition tags taken out, the ids, and the edition.
fn take_tags(s: &str) -> (String, Ids, Option<String>) {
    let chars: Vec<char> = s.chars().collect();
    let mut rest = String::new();
    let mut ids = Ids::default();
    let mut edition = None;
    let mut i = 0;
    while i < chars.len() {
        let close = match chars[i] {
            '[' => Some(']'),
            '{' => Some('}'),
            '(' => Some(')'),
            _ => None,
        };
        if let Some(close) = close
            && let Some(j) = chars[i + 1..].iter().position(|&c| c == close)
        {
            let inner: String = chars[i + 1..i + 1 + j].iter().collect();
            if take_tag(&inner, &mut ids, &mut edition) {
                rest.push(' ');
                i += j + 2;
                continue;
            }
        }
        rest.push(chars[i]);
        i += 1;
    }
    (rest, ids, edition)
}

/// One `key-value` / `key=value` tag's content into `ids` or `edition`; whether it was one.
fn take_tag(inner: &str, ids: &mut Ids, edition: &mut Option<String>) -> bool {
    let Some((key, value)) = inner.split_once(['-', '=']) else {
        return false;
    };
    let value = value.trim();
    let number = || {
        (!value.is_empty() && value.len() <= 9 && value.bytes().all(|b| b.is_ascii_digit()))
            .then(|| value.parse::<u32>().ok())
            .flatten()
    };
    match key.trim().to_lowercase().as_str() {
        "tmdb" | "tmdbid" => number().map(|n| ids.tmdb = Some(n)).is_some(),
        "tvdb" | "tvdbid" => number().map(|n| ids.tvdb = Some(n)).is_some(),
        "imdb" | "imdbid" => {
            let v = value.to_lowercase();
            let ok = v.strip_prefix("tt").is_some_and(|d| {
                !d.is_empty() && d.len() <= 12 && d.bytes().all(|b| b.is_ascii_digit())
            });
            if ok {
                ids.imdb = Some(v);
            }
            ok
        }
        "edition" if !value.is_empty() => {
            *edition = Some(edition_name(value));
            true
        }
        _ => false,
    }
}

// ---- a title from a name ----

/// What a film's (or a show's) name says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Named {
    title: String,
    year: Option<u16>,
    edition: Option<String>,
    part: Option<u8>,
    ids: Ids,
}

fn parse_name(name: &str) -> Named {
    let (rest, ids, tag_edition) = take_tags(name);
    let mut toks = tokens(&rest);
    strip_leading_groups(&mut toks);
    let has_word_before = |i: usize| toks[..i].iter().any(|t| !t.is_dash());
    let year_at = (1..toks.len())
        .rev()
        .find(|&i| tok_year(&toks[i]).is_some() && has_word_before(i));
    let (title_end, tail): (usize, Vec<&Tok>) = match year_at {
        Some(y) => {
            let cut = (0..y).find(|&i| is_tag(&toks, i)).unwrap_or(y);
            let tail = toks[cut..]
                .iter()
                .enumerate()
                .filter(|&(k, _)| cut + k != y)
                .map(|(_, t)| t)
                .collect();
            (cut, tail)
        }
        None => {
            let cut = (0..toks.len())
                .find(|&i| is_tag(&toks, i) || (i > 0 && part_at(&toks, i).is_some()))
                .unwrap_or(toks.len());
            (cut, toks[cut..].iter().collect())
        }
    };
    let tail: Vec<Tok> = tail.into_iter().cloned().collect();
    let edition = tag_edition
        .or_else(|| year_at.and_then(|y| dash_edition(&toks[y + 1..])))
        .or_else(|| {
            (0..tail.len()).find_map(|i| match tail[i].bracket {
                Some('(') => group_edition(&tail[i].text),
                None => edition_at(&tail, i).map(|e| e.0),
                Some(_) => None,
            })
        });
    let part = (0..tail.len()).find_map(|i| part_at(&tail, i).map(|p| p.0));
    Named {
        title: join_title(&toks[..title_end]),
        year: year_at.and_then(|y| tok_year(&toks[y])),
        edition,
        part,
        ids,
    }
}

/// An edition named after the year as ` - Name` (one film's versions in one folder), up to
/// the first tag or part; not a tag itself (` - 1080p` is no edition).
fn dash_edition(after: &[Tok]) -> Option<String> {
    if !after.first().is_some_and(Tok::is_dash) {
        return None;
    }
    let words: Vec<Tok> = after[1..]
        .iter()
        .enumerate()
        .take_while(|&(k, t)| {
            t.bracket.is_none() && !is_tag(&after[1..], k) && part_at(&after[1..], k).is_none()
        })
        .map(|(_, t)| t.clone())
        .collect();
    if words.is_empty() {
        return None;
    }
    if let Some((name, n)) = edition_at(&words, 0)
        && n == words.len()
    {
        return Some(name);
    }
    Some(join_title(&words)).filter(|s| !s.is_empty())
}

/// `Show - 137 [group]`: a title, a dash, a bare number that isn't a year, then only tags
/// or another dash: absolute numbering, which isn't guessed.
fn looks_absolute(toks: &[Tok]) -> bool {
    (1..toks.len().saturating_sub(1)).any(|i| {
        let n = &toks[i + 1];
        let digits = n.text.split(['v', 'V']).next().unwrap_or("");
        toks[i].is_dash()
            && n.bracket.is_none()
            && (1..=4).contains(&digits.len())
            && digits.bytes().all(|b| b.is_ascii_digit())
            && year_of(digits).is_none()
            && toks[..i].iter().any(|t| !t.is_dash())
            && toks
                .get(i + 2)
                .is_none_or(|t| t.is_dash() || is_tag(toks, i + 2))
    })
}

// ---- seasons ----

/// The season a folder's name says: `Season 1`, `Series 02`, `S3`, `Staffel 4`, `Saison 5`,
/// `Temporada 6`, `Specials` (0).
pub fn season_folder(name: &str) -> Option<u16> {
    let l = name.trim().to_lowercase();
    if matches!(l.as_str(), "specials" | "special") {
        return Some(0);
    }
    for p in ["season", "series", "staffel", "saison", "temporada", "s"] {
        let Some(rest) = l.strip_prefix(p) else {
            continue;
        };
        let rest = rest.trim_start_matches([' ', '.', '_', '-']);
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() || digits.len() > 4 {
            continue;
        }
        let after = &rest[digits.len()..];
        if p == "s" && !after.is_empty() {
            continue;
        }
        if !after.is_empty() && !after.starts_with([' ', '.', '_', '-', '(', '[']) {
            continue;
        }
        return digits.parse().ok();
    }
    None
}

/// The part a folder's name says, alone: `CD1`, `Disc 2`, `Part 3`.
fn part_folder(name: &str) -> Option<u8> {
    let toks = tokens(name);
    match part_at(&toks, 0) {
        Some((n, k)) if k == toks.len() => Some(n),
        _ => None,
    }
}

// ---- episode rules, on the name's characters (lower case) ----

/// Where a rule matched (character offsets), and what it read.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Hit {
    start: usize,
    end: usize,
    season: Option<u16>,
    episodes: Vec<u16>,
    date: Option<Date>,
}

impl Hit {
    fn numbered(start: usize, end: usize, season: Option<u16>, episodes: Vec<u16>) -> Hit {
        Hit {
            start,
            end,
            season,
            episodes,
            date: None,
        }
    }
}

fn at_boundary(c: &[char], i: usize) -> bool {
    i == 0 || !c[i - 1].is_alphanumeric()
}

/// The run of digits at `i`: its value and end, if it has 1 to `max` digits.
fn digits_at(c: &[char], i: usize, max: usize) -> Option<(u32, usize)> {
    let len = c[i.min(c.len())..]
        .iter()
        .take_while(|ch| ch.is_ascii_digit())
        .count();
    if len == 0 || len > max {
        return None;
    }
    let s: String = c[i..i + len].iter().collect();
    Some((s.parse().ok()?, i + len))
}

fn to_u16(v: u32) -> Option<u16> {
    u16::try_from(v).ok()
}

/// More episode numbers after the first (`E02`, `x02`, `_02` one more; `-03`, `-E03` up to).
fn more_episodes(c: &[char], end: usize, first: u16) -> (Vec<u16>, usize) {
    let mut eps = vec![first];
    let mut at = end;
    loop {
        let mut k = at;
        let range = c.get(k) == Some(&'-');
        let mut marker = false;
        if range || c.get(k) == Some(&'_') {
            k += 1;
            marker = !range;
        }
        if matches!(c.get(k), Some('e' | 'x')) {
            k += 1;
            marker = true;
            if c.get(k) == Some(&'p') {
                k += 1;
            }
        }
        if !(range || marker) {
            break;
        }
        let Some((v, e)) = digits_at(c, k, 4) else {
            break;
        };
        if c.get(e)
            .is_some_and(|&ch| ch.is_alphanumeric() && ch != 'e' && ch != 'x')
        {
            break;
        }
        let (Some(v), Some(&last)) = (to_u16(v), eps.last()) else {
            break;
        };
        if range {
            if v <= last || v - last > 50 {
                break;
            }
            eps.extend(last + 1..=v);
        } else {
            eps.push(v);
        }
        at = e;
    }
    (eps, at)
}

/// `S01E02`, `s01.e02`, `S01 - E02`, `S01xE02`, `S01EP02`, with more after.
fn find_sxxeyy(c: &[char]) -> Option<Hit> {
    for i in 0..c.len() {
        if c[i] != 's' || !at_boundary(c, i) {
            continue;
        }
        let Some((s, j)) = digits_at(c, i + 1, 4) else {
            continue;
        };
        let mut k = j;
        while matches!(c.get(k), Some(' ' | '.' | '_' | 'x' | '-')) {
            k += 1;
        }
        if c.get(k) != Some(&'e') {
            continue;
        }
        let mut m = k + 1;
        if c.get(m) == Some(&'p') {
            m += 1;
        }
        let Some((e, end)) = digits_at(c, m, 4) else {
            continue;
        };
        let (Some(s), Some(e)) = (to_u16(s), to_u16(e)) else {
            continue;
        };
        let (episodes, end) = more_episodes(c, end, e);
        return Some(Hit::numbered(i, end, Some(s), episodes));
    }
    None
}

/// `E02`, `EP02`, `Ep. 2`, `Episode 2` (a TV context only).
fn find_episode_only(c: &[char]) -> Option<Hit> {
    for i in 0..c.len() {
        if !at_boundary(c, i) {
            continue;
        }
        for word in ["episode", "ep", "e"] {
            let w: Vec<char> = word.chars().collect();
            if !c[i..].starts_with(&w) {
                continue;
            }
            let mut k = i + w.len();
            if word != "e" {
                while matches!(c.get(k), Some(' ' | '.' | '_' | '-')) {
                    k += 1;
                }
            }
            let Some((v, end)) = digits_at(c, k, 4) else {
                continue;
            };
            if c.get(end)
                .is_some_and(|&ch| ch.is_alphanumeric() && ch != 'e' && ch != 'x')
            {
                continue;
            }
            let Some(v) = to_u16(v) else { continue };
            let (episodes, end) = more_episodes(c, end, v);
            return Some(Hit::numbered(i, end, None, episodes));
        }
    }
    None
}

fn date(year: u32, month: u32, day: u32) -> Option<Date> {
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400) => {
            29
        }
        2 => 28,
        _ => return None,
    };
    if !(1900..=2099).contains(&year) || day == 0 || day > days {
        return None;
    }
    Some(Date {
        year: u16::try_from(year).ok()?,
        month: u8::try_from(month).ok()?,
        day: u8::try_from(day).ok()?,
    })
}

/// `2021.03.14`, `2021-03-14`, `03.14.2021` (month first).
fn find_date(c: &[char]) -> Option<Hit> {
    let sep = |k: usize| matches!(c.get(k), Some('.' | '-' | ' ' | '_'));
    for i in 0..c.len() {
        if !c[i].is_ascii_digit() || !at_boundary(c, i) {
            continue;
        }
        let Some((a, j)) = digits_at(c, i, 4) else {
            continue;
        };
        let la = j - i;
        if (la != 4 && la != 2) || !sep(j) {
            continue;
        }
        let Some((b, k)) = digits_at(c, j + 1, 2) else {
            continue;
        };
        if k - (j + 1) != 2 || !sep(k) {
            continue;
        }
        let want = if la == 4 { 2 } else { 4 };
        let Some((d, end)) = digits_at(c, k + 1, want) else {
            continue;
        };
        if end - (k + 1) != want || c.get(end).is_some_and(|ch| ch.is_alphanumeric()) {
            continue;
        }
        let found = if la == 4 {
            date(a, b, d)
        } else {
            date(d, a, b)
        };
        if let Some(found) = found {
            return Some(Hit {
                start: i,
                end,
                season: None,
                episodes: Vec::new(),
                date: Some(found),
            });
        }
    }
    None
}

/// `1x02`, `01x02`, with more after (`1x01x02`).
fn find_nxnn(c: &[char]) -> Option<Hit> {
    for i in 0..c.len() {
        if !c[i].is_ascii_digit() || !at_boundary(c, i) {
            continue;
        }
        let Some((s, j)) = digits_at(c, i, 2) else {
            continue;
        };
        if c.get(j) != Some(&'x') {
            continue;
        }
        let Some((e, end)) = digits_at(c, j + 1, 3) else {
            continue;
        };
        if end - (j + 1) < 2
            || c.get(end)
                .is_some_and(|&ch| ch.is_alphanumeric() && ch != 'x' && ch != 'e')
        {
            continue;
        }
        let (Some(s), Some(e)) = (to_u16(s), to_u16(e)) else {
            continue;
        };
        let (episodes, end) = more_episodes(c, end, e);
        return Some(Hit::numbered(i, end, Some(s), episodes));
    }
    None
}

fn roman(s: &str) -> Option<u16> {
    const R: &[&str] = &[
        "i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x", "xi", "xii", "xiii", "xiv",
        "xv", "xvi", "xvii", "xviii", "xix", "xx",
    ];
    R.iter()
        .position(|r| *r == s)
        .and_then(|p| u16::try_from(p + 1).ok())
}

/// `Part 2`, `Pt.3`, `Part VI` (a TV context only).
fn find_part_episode(c: &[char]) -> Option<Hit> {
    for i in 0..c.len() {
        if !at_boundary(c, i) {
            continue;
        }
        for word in ["part", "pt"] {
            let w: Vec<char> = word.chars().collect();
            if !c[i..].starts_with(&w) {
                continue;
            }
            let mut k = i + w.len();
            while matches!(c.get(k), Some(' ' | '.' | '_' | '-')) {
                k += 1;
            }
            if let Some((v, end)) = digits_at(c, k, 3)
                && !c.get(end).is_some_and(|ch| ch.is_alphanumeric())
                && let Some(v) = to_u16(v).filter(|&v| v > 0)
            {
                return Some(Hit::numbered(i, end, None, vec![v]));
            }
            let run = c[k.min(c.len())..]
                .iter()
                .take_while(|ch| matches!(ch, 'i' | 'v' | 'x'))
                .count();
            let end = k + run;
            if run > 0 && !c.get(end).is_some_and(|ch| ch.is_alphanumeric()) {
                let s: String = c[k..end].iter().collect();
                if let Some(v) = roman(&s) {
                    return Some(Hit::numbered(i, end, None, vec![v]));
                }
            }
        }
    }
    None
}

/// `special` as a word (a TV context only): season 0.
fn find_special(c: &[char]) -> Option<Hit> {
    let w: Vec<char> = "special".chars().collect();
    (0..c.len()).find_map(|i| {
        let end = i + w.len();
        (at_boundary(c, i)
            && c[i..].starts_with(&w)
            && !c.get(end).is_some_and(|ch| ch.is_alphanumeric()))
        .then(|| Hit::numbered(i, end, Some(0), Vec::new()))
    })
}

/// A leading number, `03 - Title`, `3. Title`, `12` (in a season folder only).
fn find_leading_number(c: &[char]) -> Option<Hit> {
    let i = c.iter().take_while(|ch| ch.is_whitespace()).count();
    let (v, end) = digits_at(c, i, 3)?;
    if c.get(end).is_some_and(|ch| ch.is_alphanumeric()) {
        return None;
    }
    Some(Hit::numbered(i, end, None, vec![to_u16(v)?]))
}

/// A list or track number leading a name (`1. Title`, `01 - Title`, `3) Title`): at most
/// three digits, then (after spaces) `.`, `-`, `–`, `)` or `_`, then a space. The rest, from
/// its first word; none when the name doesn't start so (`10 Cloverfield Way`, `3-Iron Gate`,
/// `1898`, `10.Lane.2016`) or nothing follows.
pub fn leading_index(name: &str) -> Option<&str> {
    let s = name.trim_start();
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 3 {
        return None;
    }
    let mut rest = s[digits..].trim_start_matches(' ').chars();
    if !matches!(rest.next()?, '.' | '-' | '–' | ')' | '_') {
        return None;
    }
    let tail = rest.as_str();
    if !tail.starts_with(' ') {
        return None;
    }
    Some(tail.trim_start()).filter(|t| !t.is_empty())
}

/// ` - 03` (in a season folder only).
fn find_dash_number(c: &[char]) -> Option<Hit> {
    for i in 1..c.len() {
        if c[i] != '-' || c[i - 1] != ' ' || c.get(i + 1) != Some(&' ') {
            continue;
        }
        let Some((v, end)) = digits_at(c, i + 2, 4) else {
            continue;
        };
        if c.get(end)
            .is_some_and(|&ch| ch.is_alphanumeric() && ch != 'v')
        {
            continue;
        }
        if let Some(v) = to_u16(v) {
            return Some(Hit::numbered(i - 1, end, None, vec![v]));
        }
    }
    None
}

/// The words after a match, up to the first tag: a title hint.
fn hint(s: &str) -> Option<String> {
    let mut toks = tokens(s.trim_start_matches([' ', '-', '.', '_']));
    strip_leading_groups(&mut toks);
    let cut = (0..toks.len())
        .find(|&i| is_tag(&toks, i))
        .unwrap_or(toks.len());
    Some(join_title(&toks[..cut])).filter(|t| !t.is_empty())
}

// ---- the whole path ----

/// What the file at `rel` (relative to its place, `/` between folders) is, in a place of
/// `kind`.
pub fn recognise(rel: &str, kind: PlaceKind) -> Recognised {
    let parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty()).collect();
    let Some((&file, folders)) = parts.split_last() else {
        return Recognised::Unknown {
            name: String::new(),
        };
    };
    let stem = strip_extension(file);
    let unknown = || Recognised::Unknown {
        name: stem.to_string(),
    };
    // a part folder (`CD1`) stands for the film's: the one above it is
    let (folders, folder_part) = match folders.split_last() {
        Some((last, above)) if part_folder(last).is_some() => (above, part_folder(last)),
        _ => (folders, None),
    };
    let (rest, file_ids, _) = take_tags(stem);
    let season_at = folders
        .len()
        .checked_sub(1)
        .filter(|&k| season_folder(folders[k]).is_some());
    let folder_season = season_at.and_then(|k| season_folder(folders[k]));

    if kind != PlaceKind::Films {
        let chars: Vec<char> = rest.to_lowercase().chars().collect();
        // to_lowercase can change lengths (rarely); offsets then don't fit the original
        let orig: Vec<char> = rest.chars().collect();
        let tv = kind == PlaceKind::Shows || season_at.is_some();
        let hit = find_sxxeyy(&chars)
            .or_else(|| tv.then(|| find_episode_only(&chars)).flatten())
            .or_else(|| find_date(&chars))
            .or_else(|| find_nxnn(&chars))
            .or_else(|| {
                tv.then(|| find_part_episode(&chars).or_else(|| find_special(&chars)))
                    .flatten()
            })
            .or_else(|| {
                season_at
                    .is_some()
                    .then(|| find_leading_number(&chars).or_else(|| find_dash_number(&chars)))
                    .flatten()
            })
            .or_else(|| {
                // a show's folder in a place of shows: a list number is the episode's
                (kind == PlaceKind::Shows && !folders.is_empty() && leading_index(&rest).is_some())
                    .then(|| find_leading_number(&chars))
                    .flatten()
            });
        if chars.len() == orig.len()
            && let Some(hit) = hit
        {
            let before: String = orig[..hit.start].iter().collect();
            let after: String = orig[hit.end..].iter().collect();
            if let Some(e) = episode(
                folders,
                season_at,
                &before,
                &after,
                hit,
                folder_season,
                file_ids.clone(),
            ) {
                return Recognised::Episode(e);
            }
            return unknown();
        }
        if let Some(k) = season_at {
            let show = (k > 0).then(|| parse_name(folders[k - 1]));
            return match show {
                Some(show) if !show.title.is_empty() => Recognised::Episode(Episode {
                    show: show.title,
                    year: show.year,
                    season: folder_season,
                    episodes: Vec::new(),
                    title_hint: hint(&rest),
                    date: None,
                    ids: show.ids.or(file_ids),
                }),
                _ => unknown(),
            };
        }
        if kind == PlaceKind::Shows {
            return unknown();
        }
    }

    // a film
    if kind == PlaceKind::Auto {
        let mut toks = tokens(&rest);
        strip_leading_groups(&mut toks);
        let has_year = (1..toks.len()).any(|i| tok_year(&toks[i]).is_some());
        if !has_year && looks_absolute(&toks) {
            return unknown();
        }
    }
    // a list or track number leading the name is an index: it goes, and the folder (if
    // any) names the film
    let indexed = leading_index(stem);
    let own = parse_name(indexed.unwrap_or(stem));
    let parent = folders.last().map(|f| parse_name(f));
    let mut named = match parent {
        Some(p)
            if own.year.is_none()
                && (p.year.is_some() || !p.ids.is_empty() || indexed.is_some())
                && !p.title.is_empty() =>
        {
            Named {
                title: p.title,
                year: p.year,
                edition: own.edition.or(p.edition),
                part: own.part.or(p.part),
                ids: own.ids.or(p.ids),
            }
        }
        Some(p) if !p.ids.is_empty() && same_title(&p.title, &own.title) => Named {
            ids: own.ids.clone().or(p.ids),
            ..own
        },
        _ => own,
    };
    named.part = named.part.or(folder_part);
    if named.title.is_empty() {
        return unknown();
    }
    Recognised::Film(Film {
        title: named.title,
        year: named.year,
        edition: named.edition,
        part: named.part,
        ids: named.ids,
    })
}

/// Titles that differ only in case and punctuation.
fn same_title(a: &str, b: &str) -> bool {
    let norm = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    !a.is_empty() && norm(a) == norm(b)
}

/// The episode a match makes, with its show from the folders or the name; `None` with no
/// show.
fn episode(
    folders: &[&str],
    season_at: Option<usize>,
    before: &str,
    after: &str,
    hit: Hit,
    folder_season: Option<u16>,
    file_ids: Ids,
) -> Option<Episode> {
    let from_season = season_at
        .filter(|&k| k > 0)
        .map(|k| parse_name(folders[k - 1]))
        .filter(|n| !n.title.is_empty());
    let from_name = || Some(parse_name(before)).filter(|n| !n.title.is_empty());
    let from_folder = || {
        folders
            .last()
            .filter(|f| season_folder(f).is_none())
            .map(|f| parse_name(f))
            .filter(|n| !n.title.is_empty())
    };
    let show = from_season.or_else(from_name).or_else(from_folder)?;
    Some(Episode {
        show: show.title,
        year: show.year,
        season: hit.season.or(folder_season),
        episodes: hit.episodes,
        title_hint: hint(after),
        date: hit.date,
        ids: show.ids.or(file_ids),
    })
}

#[cfg(test)]
mod tests;
