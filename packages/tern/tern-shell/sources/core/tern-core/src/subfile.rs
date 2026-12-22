// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Subtitle files beside the media, the pure part: which files in the media's folder and in
//! the subtitle folders beside it belong to it, what their names say, and their text decoded to
//! UTF-8.
//!
//! **Named after the film:** a file belongs to `Movie.mkv` when its name starts with `Movie.`
//! (letter case aside) and ends in an extension the player reads: `.srt`, `.ass`, `.ssa`,
//! `.vtt` (text), `.sup` (PGS) or `.idx` with its `.sub` (VobSub: [`crate::vobsub`]). The parts
//! between say the rest: a language (`en`, `eng`, `pt-BR`, `English`), `forced`, `sdh` or `cc`
//! (and `hi` beside a language: hearing impaired), `default`; anything else is the title. When
//! another video in the folder is named so too, and longer (`Movie.2.mkv`), its files are its
//! own (`Movie.2.en.srt`).
//!
//! **Subtitle folders:** a folder `Subs`, `Sub` or `Subtitles` (any case) beside the film
//! ([`is_subtitle_folder`]), in which the same names count; and where all it holds is one
//! film's, also names that say a language and no more (`2_English.srt`, `eng.forced.srt`,
//! `Latin American.spa.srt`). That is so when the film is the only video in its folder (a
//! sample aside), and in a folder inside it with the film's own name, as releases of a season
//! have one for each episode (`Subs/Show.S01E02/2_English.srt`). A name with any other word in
//! it may be another film's and is not taken.
//!
//! The folders are only listed (`tern_core::readonly`) and the files only read: nothing is
//! written beside the media. At most [`MAX_FILES`] files; a text file over [`MAX_TEXT_BYTES`],
//! a `.sup` over [`MAX_SUP_BYTES`] or a VobSub pair over `vobsub`'s limits is not taken.
//!
//! Text ([`decode_text`]): UTF-8 (its byte order mark skipped) as it is; UTF-16 or UTF-32
//! with a byte order mark; anything else in the Windows code page of the subtitle's language (1250
//! Central European, 1251 Cyrillic, 1253 Greek, 1254 Turkish, 1255 Hebrew, 1256 Arabic, 1257
//! Baltic), else 1252 (Latin-1 with the printable 0x80-0x9F). No byte stops it.

mod codepages;

use crate::{browse, language, vobsub};

/// Subtitle files taken beside one media file, at most (a release with every language has
/// about 40).
pub const MAX_FILES: usize = 64;
/// The largest text subtitle file read (a film's SRT is 50-200 kB).
pub const MAX_TEXT_BYTES: u64 = 4 << 20;
/// The largest `.sup` taken (a UHD film's PGS is 30-150 MB). It is read as the film plays,
/// but a seek reads it from its start (or the last place read) up to the target.
pub const MAX_SUP_BYTES: u64 = 256 << 20;

/// A subtitle file beside the media, as its name describes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExternalSub {
    /// The file's name, from the media's folder (`Subs/2_English.srt`).
    pub file: String,
    /// The `.sub` of a VobSub pair (`file` is its `.idx`), likewise; empty for the others.
    pub sub: String,
    /// Its language's stream in that `.sub`.
    pub stream: u8,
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
        !matches!(self.codec, "hdmv_pgs_subtitle" | VOBSUB)
    }
}

/// VobSub's codec name.
pub const VOBSUB: &str = "dvd_subtitle";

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
        "idx" => (VOBSUB, vobsub::MAX_IDX_BYTES),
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
    ("albanian", "sqi"),
    ("basque", "eus"),
    ("bosnian", "bos"),
    ("catalan", "cat"),
    ("estonian", "est"),
    ("farsi", "fas"),
    ("flemish", "nld"),
    ("galician", "glg"),
    ("icelandic", "isl"),
    ("latvian", "lav"),
    ("lithuanian", "lit"),
    ("macedonian", "mkd"),
    ("malay", "msa"),
    ("tamil", "tam"),
    ("telugu", "tel"),
    ("urdu", "urd"),
];

/// Words that say which kind of a language it is, in a file named only by its language: the
/// title then.
const VARIANTS: &[&str] = &[
    "america",
    "american",
    "brazil",
    "brazilian",
    "canada",
    "canadian",
    "cantonese",
    "castilian",
    "europe",
    "european",
    "france",
    "iberian",
    "latin",
    "mandarin",
    "mexican",
    "parisian",
    "portugal",
    "simplified",
    "spain",
    "traditional",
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

/// Whether a folder of this name beside a film holds subtitles.
pub fn is_subtitle_folder(name: &str) -> bool {
    ["subs", "sub", "subtitles"]
        .iter()
        .any(|f| f.eq_ignore_ascii_case(name))
}

/// A folder's files that may be the film's, with their sizes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Folder {
    /// Where it is from the media's folder: empty for that one itself, else with a slash at
    /// its end (`Subs/`).
    pub path: String,
    /// All it holds is this film's: names that say only a language count.
    pub own: bool,
    pub names: Vec<(String, u64)>,
}

/// The subtitle files found beside a media file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// By folder, then by the number in front of a name, then by name; at most [`MAX_FILES`].
    pub subs: Vec<ExternalSub>,
    /// The film's but larger than their format's cap: names, for the log.
    pub too_large: Vec<String>,
}

/// A media file, as far as telling its subtitle files goes.
#[derive(Clone, Debug)]
pub struct Film {
    stem: String,
    /// No other video is in its folder.
    alone: bool,
    /// The other videos there whose names start with this one's, without extension.
    longer: Vec<String>,
}

impl Film {
    /// The media file `media` in a folder with the entries `names`.
    pub fn new<'a>(media: &str, names: impl IntoIterator<Item = &'a str>) -> Film {
        let stem = stem(media).to_string();
        let (mut alone, mut longer) = (true, Vec::new());
        for name in names {
            if name == media || !browse::is_video(name) || is_sample(name) {
                continue;
            }
            alone = false;
            if after_stem(name, &stem).is_some_and(|rest| rest.contains('.')) {
                longer.push(self::stem(name).to_string());
            }
        }
        Film {
            stem,
            alone,
            longer,
        }
    }

    /// The only video in its folder (a sample aside).
    pub fn alone(&self) -> bool {
        self.alone
    }

    /// Whether a folder of this name in a subtitle folder is this film's: its name without
    /// the extension, any case.
    pub fn is_own_folder(&self, name: &str) -> bool {
        after_stem(&format!("{name}."), &self.stem) == Some("")
    }

    /// What follows the film's name in `name`, when the file is named after this film and
    /// not after another with a longer name.
    fn rest_of<'n>(&self, name: &'n str) -> Option<&'n str> {
        let rest = after_stem(name, &self.stem).filter(|r| !r.is_empty())?;
        let other = self.longer.iter().any(|l| after_stem(name, l).is_some());
        (!other).then_some(rest)
    }

    /// What `name`'s parts say, when it is a subtitle file of this film by its name; `own`:
    /// in a folder of this film's alone.
    fn described(&self, name: &str, own: bool) -> Option<Words> {
        match self.rest_of(name) {
            Some(rest) => {
                let middle = rest.rsplit_once('.').map_or("", |(m, _)| m);
                Some(Words::after_the_film(middle))
            }
            None if own => Words::language_only(name.rsplit_once('.')?.0),
            None => None,
        }
    }

    /// Whether `name` is worth a `stat`: a subtitle file's (a `.sub` too) and this film's.
    pub fn wants(&self, name: &str, own: bool) -> bool {
        let Some((_, ext)) = name.rsplit_once('.') else {
            return false;
        };
        let ext = ext.to_ascii_lowercase();
        (ext == "sub" || format_of(&ext).is_some()) && self.described(name, own).is_some()
    }

    /// The film's subtitle files in `folders`.
    pub fn find(&self, folders: &[Folder]) -> Found {
        let mut out = Found::default();
        for folder in folders {
            let mut here = Vec::new();
            for (name, size) in &folder.names {
                let Some((base, ext)) = name.rsplit_once('.') else {
                    continue;
                };
                let Some((codec, max)) = format_of(&ext.to_ascii_lowercase()) else {
                    continue;
                };
                let Some(words) = self.described(name, folder.own).filter(|_| *size > 0) else {
                    continue;
                };
                let file = format!("{}{name}", folder.path);
                if *size > max {
                    out.too_large.push(file);
                    continue;
                }
                let mut sub = words.sub(file, codec);
                if codec == VOBSUB {
                    // its pictures: the same name with .sub; without them it is nothing
                    let pair = folder.names.iter().find(|(n, size)| {
                        *size > 0
                            && n.rsplit_once('.')
                                .is_some_and(|(b, e)| b == base && e.eq_ignore_ascii_case("sub"))
                    });
                    match pair {
                        Some((n, size)) if *size <= vobsub::MAX_SUB_BYTES => {
                            sub.sub = format!("{}{n}", folder.path);
                        }
                        Some((n, _)) => {
                            out.too_large.push(format!("{}{n}", folder.path));
                            continue;
                        }
                        None => continue,
                    }
                }
                here.push((leading_number(name), sub));
            }
            here.sort_by(|a, b| (a.0, &a.1.file).cmp(&(b.0, &b.1.file)));
            out.subs.extend(here.into_iter().map(|(_, s)| s));
        }
        out.subs.truncate(MAX_FILES);
        out.too_large.sort();
        out
    }
}

/// A sample's name: `sample` as a word in it.
fn is_sample(name: &str) -> bool {
    name.split(|c: char| !c.is_alphanumeric())
        .any(|w| w.eq_ignore_ascii_case("sample"))
}

/// The number a name starts with (`10_English.srt`), 0 for none: so 10 comes after 9.
fn leading_number(name: &str) -> u32 {
    let digits = name.bytes().take_while(u8::is_ascii_digit).count();
    // (a film named by a number, "1917.en.srt", has the same one in all its files)
    name[..digits].parse().unwrap_or(0)
}

/// What the words of a file's name say.
#[derive(Clone, Debug, Default)]
struct Words {
    language: String,
    title: Vec<String>,
    forced: bool,
    hearing_impaired: bool,
    default: bool,
    hi_tag: bool,
}

impl Words {
    /// Takes a word that says something: a flag, or the language when none is known yet.
    fn take(&mut self, word: &str) -> bool {
        match word.to_ascii_lowercase().as_str() {
            "forced" | "foreign" => self.forced = true,
            "sdh" | "cc" => self.hearing_impaired = true,
            "hi" => self.hi_tag = true,
            "default" => self.default = true,
            _ => match language_of(word) {
                Some(l) if self.language.is_empty() => self.language = l,
                _ => return false,
            },
        }
        true
    }

    /// The parts between a film's name and the extension; what says nothing is the title.
    fn after_the_film(middle: &str) -> Words {
        let mut w = Words::default();
        for part in middle.split('.').filter(|p| !p.is_empty()) {
            if !w.take(part) {
                w.title.push(part.to_string());
            }
        }
        w.finish()
    }

    /// A name (without its extension) that says a language and no more: words that say which
    /// kind of it, flags and a number may be there too. None with any other word, or without
    /// a language.
    fn language_only(base: &str) -> Option<Words> {
        let mut w = Words::default();
        let words = base.split(|c: char| !c.is_alphanumeric() && c != '-');
        for word in words.filter(|p| !p.is_empty()) {
            // "pt-BR" is one word, "English-SDH" two
            if word.contains('-') && !w.take(word) {
                for part in word.split('-').filter(|p| !p.is_empty()) {
                    w.take_plain(part)?;
                }
            } else if !word.contains('-') {
                w.take_plain(word)?;
            }
        }
        let w = w.finish();
        (!w.language.is_empty()).then_some(w)
    }

    fn take_plain(&mut self, word: &str) -> Option<()> {
        let number = word.len() <= 3 && word.bytes().all(|b| b.is_ascii_digit());
        if number || self.take(word) {
            return Some(());
        }
        // the region after a language ("pt_BR"), or what kind of it
        let region = !self.language.is_empty()
            && word.len() == 2
            && word.bytes().all(|b| b.is_ascii_uppercase());
        let variant = VARIANTS.iter().any(|v| v.eq_ignore_ascii_case(word));
        (region || variant).then(|| self.title.push(word.to_string()))
    }

    /// `hi` beside a language means hearing impaired; alone it is Hindi.
    fn finish(mut self) -> Words {
        if self.hi_tag {
            if self.language.is_empty() {
                self.language = "hin".into();
            } else {
                self.hearing_impaired = true;
            }
        }
        self
    }

    fn sub(self, file: String, codec: &'static str) -> ExternalSub {
        ExternalSub {
            file,
            codec,
            language: self.language,
            title: crate::tag::clean(&self.title.join(" "), 64),
            forced: self.forced,
            hearing_impaired: self.hearing_impaired,
            default: self.default,
            ..ExternalSub::default()
        }
    }
}

/// The tracks of the VobSub pair `pair`: one for each language its `.idx` has, in its order,
/// what the file's name says going for all. The name's language counts where the `.idx` has
/// none for its only one; a language's name in the `.idx` is a title when it says more than
/// the language.
pub fn vobsub_tracks(pair: &ExternalSub, index: &vobsub::Index) -> Vec<ExternalSub> {
    let only = index.languages.len() == 1;
    let track = |l: &vobsub::Language| {
        let mut x = pair.clone();
        x.stream = l.stream;
        let id = language_of(&l.id).unwrap_or_default();
        if !(id.is_empty() && only) {
            x.language = id;
        }
        let more = !l.name.is_empty() && language_of(&l.name).is_none_or(|n| n != x.language);
        if more {
            let title = format!("{} {}", x.title, l.name);
            x.title = crate::tag::clean(&title, 64);
        }
        x
    };
    index.languages.iter().map(track).collect()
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
