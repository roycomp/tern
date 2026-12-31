// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A backup's file (docs/decisions/0023-weekly-backup.md, point 2): text that a person can
//! read, in which a card's wrong data costs the part it is in and no other.
//!
//! ```text
//! tern-backup 1 7 1798700000 5f1d0c3a      the format, the backup's number, when, a checksum
//!
//! == settings ==
//!  audio.dts=on                            each line of a part after a space
//! == /settings 1 8c2e91ab ==               its entries (or `empty`), its checksum
//!
//! tern-backup 1 7 1798700000 5f1d0c3a      the first line again
//! ```
//!
//! A part's checksum (CRC-32) is of the format, its name, its entries and its lines. No line of
//! a part looks like a mark, and a blank line is between two parts, so that one bit changed
//! anywhere is within one part or in neither. A part is taken only whole and only when each of
//! its lines reads ([`Read::part`]).
//!
//! Lines are fields with a tab between; in a field a backslash, a control character and a
//! byte that isn't UTF-8 are `\\`, `\t`, `\n` or `\xHH` (paths are bytes). A text (the settings,
//! the sources' two files, WireGuard's config) is a line for each of its own, so that it comes
//! back byte for byte.
//!
//! What is read or written has keys and passwords in it: nothing here is ever logged, no `Debug`
//! shows it, and the buffers are wiped ([`Wiped`]).

use tern_api::backup::{Part, PartState};
use tern_api::library::Kind;
use tern_core::prefs::VERSION_KEY;
use tern_core::store::Store;
use tern_library::introdb::gunzip::crc32;
use tern_library::recognise::PlaceKind;
use tern_library::store::State;
use tern_library::store::backup::{Choices, Mark, Picked, Sort};

use crate::library::requested::Asked;
use crate::sources::OwnSources;
use crate::ssh::Wiped;

/// The format written, and the newest read.
pub(crate) const VERSION: u32 = 1;
/// The largest file written or read: thousands of files' paths and names, many times over.
pub(crate) const MAX_BYTES: usize = 16 << 20;
const MAGIC: &str = "tern-backup";

/// WireGuard's config, and whether it was on.
pub(crate) struct Vpn {
    pub(crate) on: bool,
    pub(crate) config: Wiped,
}

/// The library's part: the user's choices and the titles asked for.
#[derive(Default)]
pub(crate) struct Library {
    pub(crate) choices: Choices,
    pub(crate) asked: Vec<Asked>,
}

/// All that is in a backup. A part that is none was empty.
#[derive(Default)]
pub(crate) struct Contents {
    pub(crate) watched: Option<Vec<Mark>>,
    pub(crate) settings: Option<Store>,
    pub(crate) sources: Option<OwnSources>,
    pub(crate) wireguard: Option<Vpn>,
    pub(crate) library: Option<Library>,
}

fn name(part: Part) -> &'static str {
    match part {
        Part::Watched => "watched",
        Part::Settings => "settings",
        Part::Sources => "sources",
        Part::WireGuard => "wireguard",
        Part::Library => "library",
    }
}

/// A part's fields written.
struct Lines(Vec<u8>);

impl Lines {
    fn line(&mut self, fields: &[&[u8]]) {
        for (i, field) in fields.iter().enumerate() {
            self.0.push(if i == 0 { b' ' } else { b'\t' });
            escape(field, &mut self.0);
        }
        self.0.push(b'\n');
    }

    /// `text` whole, a line for each of its own, after the field `tag` if there is one.
    fn text(&mut self, tag: Option<&str>, text: &[u8]) {
        for piece in text.split(|&b| b == b'\n') {
            match tag {
                Some(t) => self.line(&[t.as_bytes(), piece]),
                None => self.line(&[piece]),
            }
        }
    }
}

fn escape(field: &[u8], out: &mut Vec<u8>) {
    let plain = |s: &str, out: &mut Vec<u8>| {
        for c in s.chars() {
            match c {
                '\\' => out.extend_from_slice(b"\\\\"),
                '\t' => out.extend_from_slice(b"\\t"),
                '\n' => out.extend_from_slice(b"\\n"),
                c if c.is_ascii_control() => {
                    out.extend_from_slice(format!("\\x{:02x}", u32::from(c)).as_bytes());
                }
                c => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            }
        }
    };
    for chunk in field.utf8_chunks() {
        plain(chunk.valid(), out);
        for b in chunk.invalid() {
            out.extend_from_slice(format!("\\x{b:02x}").as_bytes());
        }
    }
}

/// `field` as it was before [`escape`], at the end of `out`; none if it was written by nothing
/// of ours.
fn unescape(field: &[u8], out: &mut Vec<u8>) -> Option<()> {
    let mut rest = field;
    while let Some((&b, after)) = rest.split_first() {
        rest = after;
        if b != b'\\' {
            out.push(b);
            continue;
        }
        let (&kind, after) = rest.split_first()?;
        rest = after;
        out.push(match kind {
            b'\\' => b'\\',
            b't' => b'\t',
            b'n' => b'\n',
            b'x' => {
                let (hex, after) = rest.split_at_checked(2)?;
                rest = after;
                u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?
            }
            _ => return None,
        });
    }
    Some(())
}

/// A line's fields, read in order.
struct Fields<'a>(std::slice::Split<'a, u8, fn(&u8) -> bool>);

impl<'a> Fields<'a> {
    fn of(line: &'a [u8]) -> Fields<'a> {
        Fields(line.split(|&b| b == b'\t'))
    }

    fn bytes(&mut self) -> Option<Vec<u8>> {
        let field = self.0.next()?;
        let mut out = Vec::with_capacity(field.len());
        unescape(field, &mut out)?;
        Some(out)
    }

    fn text(&mut self) -> Option<String> {
        String::from_utf8(self.bytes()?).ok()
    }

    /// None in it when the field is empty.
    fn some_text(&mut self) -> Option<Option<String>> {
        Some(Some(self.text()?).filter(|t| !t.is_empty()))
    }

    fn int(&mut self) -> Option<i64> {
        self.text()?.parse().ok()
    }

    fn some_int(&mut self) -> Option<Option<i64>> {
        match self.text()?.as_str() {
            "" => Some(None),
            n => Some(Some(n.parse().ok()?)),
        }
    }

    fn flag(&mut self) -> Option<bool> {
        match self.text()?.as_str() {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        }
    }

    /// `out` if no field is left.
    fn end<T>(mut self, out: T) -> Option<T> {
        self.0.next().is_none().then_some(out)
    }
}

/// A number, or nothing.
fn opt(v: Option<i64>) -> String {
    v.map(|n| n.to_string()).unwrap_or_default()
}

fn flag(v: bool) -> &'static [u8] {
    if v { b"1" } else { b"0" }
}

fn put_mark(m: &Mark, out: &mut Lines) {
    let s = &m.state;
    let title = m.title.as_ref();
    out.line(&[
        &m.path,
        m.size.to_string().as_bytes(),
        m.sort.code().to_string().as_bytes(),
        m.which.as_bytes(),
        m.edition.as_deref().unwrap_or("").as_bytes(),
        opt(m.tmdb).as_bytes(),
        m.name.0.as_bytes(),
        opt(m.name.1).as_bytes(),
        title.map_or("", |t| &t.0).as_bytes(),
        opt(title.and_then(|t| t.1)).as_bytes(),
        flag(s.watched),
        s.position_ms.to_string().as_bytes(),
        opt(s.duration_ms).as_bytes(),
        opt(s.last_played).as_bytes(),
        s.play_count.to_string().as_bytes(),
        flag(m.waiting),
    ]);
}

fn mark(line: &[u8]) -> Option<Mark> {
    let mut f = Fields::of(line);
    let path = f.bytes()?;
    let size = u64::try_from(f.int()?).ok()?;
    let sort = Sort::from_code(f.int()?)?;
    let (which, edition, tmdb) = (f.text()?, f.some_text()?, f.some_int()?);
    let name = (f.text()?, f.some_int()?);
    let title = (f.some_text()?, f.some_int()?);
    let watched = f.flag()?;
    let state = State {
        watched,
        position_ms: f.int()?,
        duration_ms: f.some_int()?,
        last_played: f.some_int()?,
        play_count: f.int()?,
    };
    let waiting = f.flag()?;
    f.end(Mark {
        path,
        size,
        sort,
        which,
        edition,
        tmdb,
        name,
        title: title.0.map(|t| (t, title.1)),
        state,
        waiting,
    })
}

fn put_library(l: &Library, out: &mut Lines) {
    for (path, at) in &l.choices.added {
        out.line(&[b"added", at.to_string().as_bytes(), path]);
    }
    for (path, kind) in &l.choices.folders {
        out.line(&[b"folder", kind.code().to_string().as_bytes(), path]);
    }
    for t in &l.choices.titles {
        out.line(&[
            if t.film { b"film" } else { b"show" },
            t.tmdb.to_string().as_bytes(),
            t.poster.as_deref().unwrap_or("").as_bytes(),
            t.backdrop.as_deref().unwrap_or("").as_bytes(),
        ]);
    }
    for (kind, tmdb, at) in &l.asked {
        out.line(&[
            match kind {
                Kind::Films => b"asked-film",
                Kind::Shows => b"asked-show",
            },
            tmdb.to_string().as_bytes(),
            at.to_string().as_bytes(),
        ]);
    }
}

fn library(lines: &[&[u8]]) -> Option<Library> {
    let mut l = Library::default();
    for line in lines {
        let mut f = Fields::of(line);
        let what = f.text()?;
        let n = f.int()?;
        match what.as_str() {
            "added" => l.choices.added.push((f.bytes()?, n)),
            "folder" => {
                let kind = PlaceKind::from_code(n);
                if kind.code() != n {
                    return None;
                }
                l.choices.folders.push((f.bytes()?, kind));
            }
            "film" | "show" => l.choices.titles.push(Picked {
                film: what == "film",
                tmdb: n,
                poster: f.some_text()?,
                backdrop: f.some_text()?,
            }),
            "asked-film" => l
                .asked
                .push((Kind::Films, u64::try_from(n).ok()?, f.int()?)),
            "asked-show" => l
                .asked
                .push((Kind::Shows, u64::try_from(n).ok()?, f.int()?)),
            _ => return None,
        }
        f.end(())?;
    }
    Some(l)
}

/// The text whose lines all have the field `tag` first, or are nothing but the text's (no
/// tag); none if one hasn't, or there is none.
fn text(lines: &[&[u8]], tag: Option<&str>) -> Option<Wiped> {
    // room for all of it at once: a buffer that grows leaves copies behind
    let room = lines.iter().map(|l| l.len() + 1).sum();
    let mut out = Wiped(Vec::with_capacity(room));
    let mut any = false;
    for line in lines {
        let piece = match tag {
            None => line,
            Some(tag) => match line.split_at_checked(tag.len())? {
                (t, rest) if t == tag.as_bytes() => rest.strip_prefix(b"\t")?,
                _ => return None,
            },
        };
        if any {
            out.0.push(b'\n');
        }
        any = true;
        unescape(piece, &mut out.0)?;
    }
    any.then_some(out)
}

fn string(mut text: Wiped) -> Option<String> {
    String::from_utf8(std::mem::take(&mut text.0))
        .map_err(|e| drop(Wiped(e.into_bytes())))
        .ok()
}

const LIST: &str = "list";
const PASSWORDS: &str = "passwords";
const CONFIG: &str = "config";

/// How many of a part are what a UI is told ([`PartState::Ready`]).
fn entries(contents: &Contents, part: Part) -> Option<u32> {
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    match part {
        Part::Watched => contents
            .watched
            .as_ref()
            .map(|m| tern_library::store::backup::titles_marked(m)),
        Part::Settings => contents
            .settings
            .as_ref()
            // (not the number of the set they are of)
            .map(|s| count(s.entries().filter(|(k, _)| *k != VERSION_KEY).count())),
        Part::Sources => contents.sources.as_ref().map(|s| count(s.len())),
        Part::WireGuard => contents.wireguard.as_ref().map(|_| 1),
        Part::Library => contents
            .library
            .as_ref()
            .map(|l| l.choices.made() + count(l.asked.len())),
    }
}

fn head(version: u32, number: u64, at: u64) -> String {
    let said = format!("{MAGIC} {version} {number} {at}");
    format!("{said} {:08x}\n", crc32(0, said.as_bytes()))
}

fn checksum(version: u32, part: Part, entries: &str, lines: &[u8]) -> u32 {
    let first = format!("{version} {} {entries}\n", name(part));
    crc32(crc32(0, first.as_bytes()), lines)
}

/// The backup `number`, made `at`, with `contents`.
pub(crate) fn write(number: u64, at: u64, contents: &Contents) -> Wiped {
    let marks = contents.watched.as_ref().map_or(0, Vec::len);
    let added = (contents.library.as_ref()).map_or(0, |l| l.choices.added.len());
    let mut out = Wiped(Vec::with_capacity((1 << 18) + marks * 512 + added * 256));
    let head = head(VERSION, number, at);
    out.0.extend_from_slice(head.as_bytes());
    for part in Part::ALL {
        let begun = format!("\n== {} ==\n", name(part));
        out.0.extend_from_slice(begun.as_bytes());
        let from = out.0.len();
        let mut lines = Lines(std::mem::take(&mut out.0));
        match part {
            Part::Watched => {
                for m in contents.watched.iter().flatten() {
                    put_mark(m, &mut lines);
                }
            }
            Part::Settings => {
                if let Some(s) = &contents.settings {
                    let mut text = s.to_text();
                    lines.text(None, text.as_bytes());
                    crate::ssh::wipe_string(&mut text);
                }
            }
            Part::Sources => {
                if let Some(s) = &contents.sources {
                    lines.text(Some(LIST), s.list.as_bytes());
                    lines.text(Some(PASSWORDS), s.secrets.as_bytes());
                }
            }
            Part::WireGuard => {
                if let Some(w) = &contents.wireguard {
                    lines.line(&[if w.on { b"on" } else { b"off" }]);
                    lines.text(Some(CONFIG), &w.config.0);
                }
            }
            Part::Library => {
                if let Some(l) = &contents.library {
                    put_library(l, &mut lines);
                }
            }
        }
        out.0 = lines.0;
        let entries = entries(contents, part).map_or("empty".to_string(), |n| n.to_string());
        let sum = checksum(VERSION, part, &entries, out.0.get(from..).unwrap_or(&[]));
        let ended = format!("== /{} {entries} {sum:08x} ==\n", name(part));
        out.0.extend_from_slice(ended.as_bytes());
    }
    out.0.push(b'\n');
    out.0.extend_from_slice(head.as_bytes());
    out
}

/// What a part of a file is.
enum Section<'a> {
    Whole { entries: u32, lines: Vec<&'a [u8]> },
    Empty,
    Damaged,
}

/// A backup's file, read and checked. `T`: a part whole, none if it was empty, an error if it
/// is damaged.
pub(crate) struct Read<'a> {
    /// The backup's number; none when neither line that has it reads.
    pub(crate) number: Option<u64>,
    /// It was written by a newer Tern, in a format this one doesn't know.
    pub(crate) newer: bool,
    parts: [Section<'a>; Part::ALL.len()],
}

/// A part that doesn't read as it was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Damaged;

type Got<T> = Result<Option<T>, Damaged>;

/// The version and the number of a first or a last line that reads.
fn read_head(line: &[u8]) -> Option<(u32, u64)> {
    let line = std::str::from_utf8(line).ok()?;
    let (said, sum) = line.rsplit_once(' ')?;
    if sum != format!("{:08x}", crc32(0, said.as_bytes())) {
        return None;
    }
    let mut words = said.split(' ');
    let version = (words.next()? == MAGIC).then(|| words.next())??;
    // a newer one's line may say more
    Some((version.parse().ok()?, words.next()?.parse().ok()?))
}

fn read_part<'a>(lines: &[&'a [u8]], part: Part) -> Section<'a> {
    let begun = format!("== {} ==", name(part));
    let ends = format!("== /{} ", name(part));
    let found = |what: &dyn Fn(&[u8]) -> bool| {
        let mut at = lines.iter().enumerate().filter(|(_, l)| what(l));
        // two of them: not as it was written
        at.next().map(|(i, _)| i).filter(|_| at.next().is_none())
    };
    let whole = || {
        let from = found(&|l| l == begun.as_bytes())?;
        let to = found(&|l| l.starts_with(ends.as_bytes()))?;
        let inside = lines.get(from + 1..to)?;
        let said = std::str::from_utf8(lines.get(to)?).ok()?;
        let (entries, sum) = said
            .strip_prefix(ends.as_str())?
            .strip_suffix(" ==")?
            .split_once(' ')?;
        let mut bytes = Wiped(Vec::with_capacity(inside.iter().map(|l| l.len() + 1).sum()));
        for line in inside {
            bytes.0.extend_from_slice(line);
            bytes.0.push(b'\n');
        }
        if sum != format!("{:08x}", checksum(VERSION, part, entries, &bytes.0)) {
            return None;
        }
        if entries == "empty" {
            return inside.is_empty().then_some(Section::Empty);
        }
        Some(Section::Whole {
            entries: entries.parse().ok()?,
            lines: inside
                .iter()
                .map(|l| l.strip_prefix(b" "))
                .collect::<Option<_>>()?,
        })
    };
    whole().unwrap_or(Section::Damaged)
}

/// A backup's file, whatever is left of it.
pub(crate) fn read(bytes: &[u8]) -> Read<'_> {
    let body = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let lines: Vec<&[u8]> = body.split(|&b| b == b'\n').collect();
    let head = [lines.first(), lines.last()]
        .into_iter()
        .flatten()
        .find_map(|l| read_head(l));
    let newer = head.is_some_and(|(version, _)| version > VERSION);
    Read {
        number: head.map(|(_, number)| number),
        newer,
        parts: Part::ALL.map(|p| match newer {
            true => Section::Damaged,
            false => read_part(&lines, p),
        }),
    }
}

impl Read<'_> {
    fn section<T>(&self, part: Part, read: impl FnOnce(&[&[u8]]) -> Option<T>) -> Got<T> {
        let at = Part::ALL.iter().position(|p| *p == part);
        match at.and_then(|i| self.parts.get(i)) {
            Some(Section::Whole { lines, .. }) => read(lines).map(Some).ok_or(Damaged),
            Some(Section::Empty) => Ok(None),
            Some(Section::Damaged) | None => Err(Damaged),
        }
    }

    pub(crate) fn watched(&self) -> Got<Vec<Mark>> {
        self.section(Part::Watched, |lines| {
            lines.iter().map(|l| mark(l)).collect()
        })
    }

    pub(crate) fn settings(&self) -> Got<Store> {
        self.section(Part::Settings, |lines| {
            let text = text(lines, None)?;
            match Store::parse(&text.0) {
                (store, None) => Some(store),
                (_, Some(_)) => None,
            }
        })
    }

    pub(crate) fn sources(&self) -> Got<OwnSources> {
        self.section(Part::Sources, |lines| {
            Some(OwnSources {
                list: string(text_of(lines, LIST)?)?,
                secrets: string(text_of(lines, PASSWORDS)?)?,
            })
        })
    }

    pub(crate) fn wireguard(&self) -> Got<Vpn> {
        self.section(Part::WireGuard, |lines| {
            let (first, config) = lines.split_first()?;
            Some(Vpn {
                on: match *first {
                    b"on" => true,
                    b"off" => false,
                    _ => return None,
                },
                config: text(config, Some(CONFIG))?,
            })
        })
    }

    pub(crate) fn library(&self) -> Got<Library> {
        self.section(Part::Library, library)
    }

    /// The part as a UI is told of it.
    pub(crate) fn part(&self, part: Part) -> PartState {
        fn state<T>(got: Got<T>) -> Result<bool, Damaged> {
            got.map(|t| t.is_some())
        }
        let read = match part {
            Part::Watched => state(self.watched()),
            Part::Settings => state(self.settings()),
            Part::Sources => state(self.sources()),
            Part::WireGuard => state(self.wireguard()),
            Part::Library => state(self.library()),
        };
        let at = Part::ALL.iter().position(|p| *p == part);
        match (read, at.and_then(|i| self.parts.get(i))) {
            (Ok(true), Some(Section::Whole { entries, .. })) => {
                PartState::Ready { entries: *entries }
            }
            (Ok(false), _) => PartState::Empty,
            _ => PartState::Damaged,
        }
    }

    /// Whether nothing of it reads.
    pub(crate) fn nothing(&self) -> bool {
        self.parts.iter().all(|p| matches!(p, Section::Damaged))
    }
}

/// [`text`] among lines with other tags.
fn text_of(lines: &[&[u8]], tag: &str) -> Option<Wiped> {
    let other = if tag == LIST { PASSWORDS } else { LIST };
    let tagged = |l: &&[u8], t: &str| {
        l.strip_prefix(t.as_bytes())
            .is_some_and(|rest| rest.starts_with(b"\t"))
    };
    let mut mine = Vec::with_capacity(lines.len());
    for line in lines {
        if tagged(line, tag) {
            mine.push(*line);
        } else if !tagged(line, other) {
            return None;
        }
    }
    text(&mine, Some(tag))
}

#[cfg(test)]
mod tests;
