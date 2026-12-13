// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Subtitle files beside the media, the pure part: which files in the media's folder belong
//! to it, what their names say, and their text decoded to UTF-8.
//!
//! A file belongs to `Movie.mkv` when its name starts with `Movie.` (letter case aside) and
//! ends in an extension FFmpeg demuxes in the image: `.srt`, `.ass`, `.ssa`, `.vtt` (text) or
//! `.sup` (PGS). The parts between say the rest: a language (`en`, `eng`, `pt-BR`,
//! `English`), `forced`, `sdh` or `cc` (and `hi` beside a language: hearing impaired),
//! `default`; anything else is the title. VobSub (`.idx` with `.sub`) is not taken: FFmpeg's
//! demuxer opens the `.sub` by its own path, past Tern's read-only opener.
//!
//! The folder is only listed (`tern_core::readonly`) and the files only read: nothing is
//! written beside the media. At most [`MAX_FILES`] files; a text file over
//! [`MAX_TEXT_BYTES`] or a `.sup` over [`MAX_SUP_BYTES`] is not taken.
//!
//! Text ([`decode_text`]): UTF-8 (its byte order mark skipped) as it is; UTF-16 or UTF-32
//! with a byte order mark; anything else in the Windows code page of the subtitle's language (1250
//! Central European, 1251 Cyrillic, 1253 Greek, 1254 Turkish, 1255 Hebrew, 1256 Arabic, 1257
//! Baltic), else 1252 (Latin-1 with the printable 0x80-0x9F). No byte stops it.

mod codepages;

use crate::language;

/// Subtitle files taken beside one media file, at most.
pub const MAX_FILES: usize = 32;
/// The largest text subtitle file read (a film's SRT is 50-200 kB).
pub const MAX_TEXT_BYTES: u64 = 4 << 20;
/// The largest `.sup` taken (a UHD film's PGS is 30-150 MB). It is read as the film plays,
/// but a seek reads it from its start (or the last place read) up to the target.
pub const MAX_SUP_BYTES: u64 = 256 << 20;

/// A subtitle file beside the media, as its name describes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExternalSub {
    /// The file's name in the media's folder.
    pub file: String,
    /// FFmpeg's codec name for its format ("subrip", "ass", "webvtt", "hdmv_pgs_subtitle").
    pub codec: &'static str,
    /// The language tag from the name (ISO 639-2/T), empty when none.
    pub language: String,
    pub title: String,
    pub forced: bool,
    pub hearing_impaired: bool,
    pub default: bool,
}

impl ExternalSub {
    /// Text read whole into memory, rather than pictures read as the film plays.
    pub fn text(&self) -> bool {
        self.codec != "hdmv_pgs_subtitle"
    }
}

/// FFmpeg's demuxer for a text subtitle file, by its name's extension (any case): the file
/// is parsed as what its name says, not as whatever a probe makes of it.
pub fn text_demuxer(file: &str) -> Option<&'static str> {
    let (_, ext) = file.rsplit_once('.')?;
    Some(match ext.to_ascii_lowercase().as_str() {
        "srt" => "srt",
        "ass" | "ssa" => "ass",
        "vtt" => "webvtt",
        _ => return None,
    })
}

/// The codec for a file extension (lower case), and the largest such file taken.
fn format_of(ext: &str) -> Option<(&'static str, u64)> {
    Some(match ext {
        "srt" => ("subrip", MAX_TEXT_BYTES),
        "ass" | "ssa" => ("ass", MAX_TEXT_BYTES),
        "vtt" => ("webvtt", MAX_TEXT_BYTES),
        "sup" => ("hdmv_pgs_subtitle", MAX_SUP_BYTES),
        _ => return None,
    })
}

/// English names of languages subtitle files are named with, to ISO 639-2/T.
const NAMES: &[(&str, &str)] = &[
    ("english", "eng"),
    ("french", "fra"),
    ("german", "deu"),
    ("spanish", "spa"),
    ("italian", "ita"),
    ("portuguese", "por"),
    ("dutch", "nld"),
    ("swedish", "swe"),
    ("norwegian", "nor"),
    ("danish", "dan"),
    ("finnish", "fin"),
    ("polish", "pol"),
    ("czech", "ces"),
    ("slovak", "slk"),
    ("hungarian", "hun"),
    ("romanian", "ron"),
    ("greek", "ell"),
    ("turkish", "tur"),
    ("russian", "rus"),
    ("ukrainian", "ukr"),
    ("bulgarian", "bul"),
    ("serbian", "srp"),
    ("croatian", "hrv"),
    ("slovenian", "slv"),
    ("hebrew", "heb"),
    ("arabic", "ara"),
    ("persian", "fas"),
    ("chinese", "zho"),
    ("japanese", "jpn"),
    ("korean", "kor"),
    ("thai", "tha"),
    ("vietnamese", "vie"),
    ("hindi", "hin"),
    ("indonesian", "ind"),
];

fn language_of(tag: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    if let Some((_, code)) = NAMES.iter().find(|(n, _)| *n == lower) {
        return Some((*code).to_string());
    }
    // a two- or three-letter code, with a region after a hyphen or underscore
    let primary = lower.split(['-', '_']).next().unwrap_or("");
    if !(2..=3).contains(&primary.len()) {
        return None;
    }
    language::canonical(&lower)
}

/// The media file's name without its extension.
fn stem(media: &str) -> &str {
    match media.rsplit_once('.') {
        Some((s, _)) if !s.is_empty() => s,
        _ => media,
    }
}

/// What follows `stem` and a dot at the start of `name`, the letters compared without case
/// one by one (a letter's lower case can have another length in bytes: `İ`, the Kelvin
/// sign); `None` when `name` doesn't start so.
fn after_stem<'a>(name: &'a str, stem: &str) -> Option<&'a str> {
    let mut chars = name.char_indices();
    for s in stem.chars() {
        let (_, c) = chars.next()?;
        if c != s && !c.to_lowercase().eq(s.to_lowercase()) {
            return None;
        }
    }
    match chars.next() {
        Some((i, '.')) => name.get(i + 1..),
        _ => None,
    }
}

/// Whether `name` in the media's folder may be a subtitle file of the media file `media`
/// (its name and a dot, any case, then more): the names worth a `stat`.
pub fn belongs(media: &str, name: &str) -> bool {
    name != media && after_stem(name, stem(media)).is_some_and(|rest| !rest.is_empty())
}

/// The subtitle files found beside a media file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// In name order, at most [`MAX_FILES`].
    pub subs: Vec<ExternalSub>,
    /// Named for the media but larger than their format's cap: names, for the log.
    pub too_large: Vec<String>,
}

/// The subtitle files in `names` (the media folder's entries, with their sizes) that belong
/// to the media file `media` (its file name).
pub fn find(media: &str, names: &[(String, u64)]) -> Found {
    let stem = stem(media);
    let mut out = Found::default();
    for (name, size) in names {
        let Some(rest) = after_stem(name, stem).filter(|r| !r.is_empty()) else {
            continue;
        };
        let (middle, ext) = rest.rsplit_once('.').unwrap_or(("", rest));
        let Some((codec, max)) = format_of(&ext.to_ascii_lowercase()) else {
            continue;
        };
        if *size == 0 {
            continue;
        }
        if *size > max {
            out.too_large.push(name.clone());
            continue;
        }
        out.subs.push(describe(name, codec, middle));
    }
    out.subs.sort_by(|a, b| a.file.cmp(&b.file));
    out.subs.truncate(MAX_FILES);
    out.too_large.sort();
    out
}

/// What the parts between the base name and the extension say.
fn describe(file: &str, codec: &'static str, middle: &str) -> ExternalSub {
    let mut sub = ExternalSub {
        file: file.to_string(),
        codec,
        ..ExternalSub::default()
    };
    let mut title = Vec::new();
    let mut hi_tag = false;
    for part in middle.split('.').filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "forced" | "foreign" => sub.forced = true,
            "sdh" | "cc" => sub.hearing_impaired = true,
            "hi" => hi_tag = true,
            "default" => sub.default = true,
            _ => match language_of(part) {
                Some(l) if sub.language.is_empty() => sub.language = l,
                _ => title.push(part),
            },
        }
    }
    // `hi` beside a language means hearing impaired; alone it is Hindi
    if hi_tag {
        if sub.language.is_empty() {
            sub.language = "hin".into();
        } else {
            sub.hearing_impaired = true;
        }
    }
    sub.title = crate::tag::clean(&title.join(" "), 64);
    sub
}

/// A subtitle file's bytes as text (module comment), and the encoding taken.
pub fn decode_text(bytes: &[u8], language: &str) -> (String, &'static str) {
    if let Some(rest) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return (String::from_utf8_lossy(rest).into_owned(), "UTF-8");
    }
    // UTF-32's marks first: UTF-32LE's starts like UTF-16LE's
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe, 0, 0]) {
        return (utf32(rest, u32::from_le_bytes), "UTF-32LE");
    }
    if let Some(rest) = bytes.strip_prefix(&[0, 0, 0xfe, 0xff]) {
        return (utf32(rest, u32::from_be_bytes), "UTF-32BE");
    }
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        return (utf16(rest, u16::from_le_bytes), "UTF-16LE");
    }
    if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        return (utf16(rest, u16::from_be_bytes), "UTF-16BE");
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return (s.to_string(), "UTF-8");
    }
    let (table, name) = codepage_for(language);
    let text = bytes
        .iter()
        .map(|&b| {
            if b < 0x80 {
                char::from(b)
            } else {
                char::from_u32(u32::from(table[usize::from(b - 0x80)])).unwrap_or('\u{fffd}')
            }
        })
        .collect();
    (text, name)
}

fn utf16(bytes: &[u8], word: fn([u8; 2]) -> u16) -> String {
    let units = bytes.as_chunks::<2>().0.iter().map(|&c| word(c));
    char::decode_utf16(units)
        .map(|r| r.unwrap_or('\u{fffd}'))
        .collect()
}

fn utf32(bytes: &[u8], word: fn([u8; 4]) -> u32) -> String {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&c| char::from_u32(word(c)).unwrap_or('\u{fffd}'))
        .collect()
}

/// The Windows code page a subtitle in `language` is most likely written in.
fn codepage_for(language: &str) -> (&'static [u16; 128], &'static str) {
    let lang = language::canonical(language).unwrap_or_default();
    match lang.as_str() {
        "ces" | "slk" | "pol" | "hun" | "slv" | "hrv" | "bos" | "ron" | "sqi" => {
            (&codepages::CP1250, "Windows-1250")
        }
        "rus" | "ukr" | "bel" | "bul" | "mkd" | "srp" => (&codepages::CP1251, "Windows-1251"),
        "ell" => (&codepages::CP1253, "Windows-1253"),
        "tur" | "aze" => (&codepages::CP1254, "Windows-1254"),
        "heb" | "yid" => (&codepages::CP1255, "Windows-1255"),
        "ara" | "fas" | "urd" => (&codepages::CP1256, "Windows-1256"),
        "lit" | "lav" | "est" => (&codepages::CP1257, "Windows-1257"),
        _ => (&codepages::CP1252, "Windows-1252"),
    }
}

#[cfg(test)]
mod tests;
