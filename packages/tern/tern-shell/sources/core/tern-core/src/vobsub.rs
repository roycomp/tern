// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! VobSub beside the film: an `.idx`, text that lists when each picture shows and where it is,
//! with a `.sub`, the pictures (an MPEG program stream), several languages in the one pair.
//! Pure: a reader of its own over files the caller has opened. FFmpeg's demuxer opens the
//! `.sub` itself, by a path it makes from the `.idx`'s, through a context the caller can't
//! reach (libavformat/mpeg.c, `vobsub_read_header`): past Tern's read-only opener. Only the
//! container is read here; a picture's bytes go to FFmpeg's `dvd_subtitle` decoder with the
//! `.idx`'s header, as an embedded VobSub track's do, so its forced pictures are told the same
//! way.
//!
//! Neither file is believed: an `.idx` is read up to [`MAX_IDX_BYTES`], lines that aren't what
//! they should be are passed over, and a picture is read from where the `.idx` says it is, at
//! most [`MAX_PICTURE_READ`] of the `.sub`; one that isn't there is skipped, within the bounds
//! of [`Pictures::read`].

use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use crate::readonly::MediaFile;

/// The largest `.idx` read (40 languages of a film's lines are about 3 MB), and the largest
/// `.sub` taken.
pub const MAX_IDX_BYTES: u64 = 4 << 20;
pub const MAX_SUB_BYTES: u64 = 512 << 20;
/// The most read of a `.sub` for one picture (they are 2 to 20 kB; the format's 16-bit size
/// allows 64, the HD DVD kind more).
pub const MAX_PICTURE_READ: usize = 1 << 20;
/// The languages a pair can hold: the streams 0x20 to 0x3F.
pub const MAX_LANGUAGES: usize = 32;
/// Pictures taken of one language (a film has 1000 to 2000).
const MAX_CUES: usize = 20_000;
/// The latest time taken: 48 hours.
const MAX_TIME_US: i64 = 48 * 3600 * 1_000_000;
/// Pictures passed over in one [`Pictures::read`] because they aren't where the `.idx` says,
/// and those of one language in all: each costs a read of the share, on the thread that reads
/// the film.
const MISSING_IN_A_ROW: usize = 8;
const MAX_MISSING: u64 = 64;
/// The header kept for the decoder (`size:` and `palette:` are what it reads).
const MAX_HEADER: usize = 16 << 10;

/// What an `.idx` says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Index {
    /// Its lines before the first language, comments left out: the decoder's extradata.
    pub header: String,
    /// Those with pictures, in the file's order.
    pub languages: Vec<Language>,
}

/// One of its languages.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Language {
    /// Its two-letter code as the file has it ("en"; "--" for none).
    pub id: String,
    /// Its name as the file has it ("English"), if any.
    pub name: String,
    /// Its stream in the `.sub`, from 0.
    pub stream: u8,
    /// When each picture shows (µs of file time) and where it is in the `.sub`, by time.
    pub cues: Vec<(i64, u64)>,
}

/// `h:m:s:ms` in milliseconds, up to [`MAX_TIME_US`].
fn clock(text: &str) -> Option<i64> {
    let mut parts = text.trim().split(':').map(|p| p.trim().parse::<u32>().ok());
    let mut next = || parts.next().flatten().map(i64::from);
    let (h, m, s, ms) = (next()?, next()?, next()?, next()?);
    // (four parts of 32 bits: the sum fits)
    let ms = ((h * 60 + m) * 60 + s) * 1000 + ms;
    (ms <= MAX_TIME_US / 1000).then_some(ms)
}

/// Reads an `.idx`'s text. The lines: `id: en, index: 0` begins a language, `alt: English`
/// names it, `timestamp: 00:01:02:345, filepos: 0000a800` is a picture of it, `delay:` moves
/// the ones after it; what comes before the first language is the header.
pub fn parse(bytes: &[u8]) -> Index {
    let text = String::from_utf8_lossy(bytes);
    let mut out = Index::default();
    let mut current: Option<usize> = None;
    let (mut delay, mut header_over) = (0i64, false);
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        let (key, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.trim();
        match key {
            "id" => {
                header_over = true;
                let (id, rest) = value.split_once(',').unwrap_or((value, ""));
                let number = rest.trim().strip_prefix("index:");
                let stream = number.map_or(Some(0), |n| n.trim().parse::<u8>().ok());
                current = stream
                    .filter(|s| usize::from(*s) < MAX_LANGUAGES)
                    .map(|stream| {
                        // one stream listed twice is one language, as in the .sub
                        let known = out.languages.iter().position(|l| l.stream == stream);
                        known.unwrap_or_else(|| {
                            out.languages.push(Language {
                                id: id.trim().chars().take(16).collect(),
                                stream,
                                ..Language::default()
                            });
                            out.languages.len() - 1
                        })
                    });
            }
            "alt" => {
                header_over = true;
                if let Some(l) = current.and_then(|i| out.languages.get_mut(i)) {
                    l.name = crate::tag::clean(value, 64);
                }
            }
            "delay" => {
                let (minus, t) = match value.strip_prefix('-') {
                    Some(t) => (true, t),
                    None => (false, value.strip_prefix('+').unwrap_or(value)),
                };
                if let Some(ms) = clock(t) {
                    delay = if minus { -ms } else { ms };
                }
            }
            "timestamp" => {
                let Some(l) = current.and_then(|i| out.languages.get_mut(i)) else {
                    continue;
                };
                let cue = value.split_once(',').and_then(|(t, rest)| {
                    let at = rest.trim().strip_prefix("filepos:")?.trim();
                    let us = clock(t)?.checked_add(delay)?.checked_mul(1000)?;
                    let at = u64::from_str_radix(at, 16).ok()?;
                    (0..=MAX_TIME_US).contains(&us).then_some((us, at))
                });
                if let Some(cue) = cue.filter(|_| l.cues.len() < MAX_CUES) {
                    l.cues.push(cue);
                }
            }
            _ if header_over || line.is_empty() || line.starts_with('#') => {}
            _ if out.header.len() + line.len() < MAX_HEADER => {
                out.header.push_str(line);
                out.header.push('\n');
            }
            _ => {}
        }
    }
    out.languages.retain(|l| !l.cues.is_empty());
    for l in &mut out.languages {
        l.cues.sort_unstable();
    }
    out
}

/// The `.idx` at `idx`, read whole; one over [`MAX_IDX_BYTES`] isn't taken.
pub fn read_index(idx: &Path) -> io::Result<Index> {
    let mut bytes = Vec::new();
    let mut file = MediaFile::open(idx)?.take(MAX_IDX_BYTES + 1);
    file.read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_IDX_BYTES {
        return Err(io::Error::other("the .idx is too large"));
    }
    Ok(parse(&bytes))
}

/// Opens the pair for the language whose stream is `stream`: the header for its decoder, and
/// its pictures. Both files are opened read-only, the `.sub` at the path given.
pub fn open(idx: &Path, sub: &Path, stream: u8) -> io::Result<(String, Pictures<MediaFile>)> {
    let index = read_index(idx)?;
    let language = index.languages.into_iter().find(|l| l.stream == stream);
    let language = language.ok_or_else(|| io::Error::other("no such language in the .idx"))?;
    let sub = MediaFile::open(sub)?;
    if sub.len()? > MAX_SUB_BYTES {
        return Err(io::Error::other("the .sub is too large"));
    }
    Ok((index.header, Pictures::new(sub, language)))
}

/// The pictures of one language, read as the film plays.
pub struct Pictures<R> {
    sub: R,
    stream: u8,
    cues: Vec<(i64, u64)>,
    next: usize,
    /// Pictures that weren't where the `.idx` says; they are looked for once.
    pub missing: u64,
}

impl<R: Read + Seek> Pictures<R> {
    pub fn new(sub: R, language: Language) -> Self {
        Pictures {
            sub,
            stream: language.stream,
            cues: language.cues,
            next: 0,
            missing: 0,
        }
    }

    /// To the picture that may show at `at_us` (file time): the last one that starts by then.
    pub fn seek(&mut self, at_us: i64) {
        let after = self.cues.partition_point(|c| c.0 <= at_us);
        self.next = after.saturating_sub(1);
    }

    /// The next picture's time (µs) and bytes, a whole DVD subpicture; none after the last.
    /// Pictures that aren't there are passed over, [`MISSING_IN_A_ROW`] at most: then it is an
    /// error, and the next call goes on after them. Once [`MAX_MISSING`] were missing the pair
    /// is taken for broken: every call is an error, and nothing more is read.
    pub fn read(&mut self) -> io::Result<Option<(i64, Vec<u8>)>> {
        let broken = |what: &str| Err(io::Error::new(io::ErrorKind::InvalidData, what));
        for _ in 0..MISSING_IN_A_ROW {
            if self.missing >= MAX_MISSING {
                return broken("too many pictures aren't where the .idx says");
            }
            let Some(&(start, at)) = self.cues.get(self.next) else {
                return Ok(None);
            };
            // one that can't be read (the share gone) is not passed over
            if let Some(p) = subpicture(&mut self.sub, at, self.stream)? {
                self.next += 1;
                return Ok(Some((start, p)));
            }
            // not looked for again after a seek
            self.cues.remove(self.next);
            self.missing += 1;
        }
        broken("several pictures in a row aren't where the .idx says")
    }
}

/// The part of the `.sub` read for a picture, longer as it is asked for.
struct Window<'a, R> {
    r: &'a mut R,
    buf: Vec<u8>,
    ended: bool,
}

impl<R: Read> Window<'_, R> {
    /// The `n` bytes from `at`; none past the file's end or the most read for a picture.
    fn get(&mut self, at: usize, n: usize) -> io::Result<Option<&[u8]>> {
        const STEP: usize = 16 << 10;
        let end = at.saturating_add(n);
        while self.buf.len() < end && !self.ended && end <= MAX_PICTURE_READ {
            let had = self.buf.len();
            let mut step = self.r.by_ref().take(STEP as u64);
            step.read_to_end(&mut self.buf)?;
            self.ended = self.buf.len() < had + STEP;
        }
        Ok(self.buf.get(at..end))
    }
}

fn be16(b: &[u8]) -> usize {
    usize::from(b[0]) << 8 | usize::from(b[1])
}

/// The subpicture of `stream` that starts at `at`: the payload of its packets put together up
/// to the size it begins with. None when there is no whole one there.
fn subpicture<R: Read + Seek>(r: &mut R, at: u64, stream: u8) -> io::Result<Option<Vec<u8>>> {
    const PACK: u8 = 0xBA;
    const PRIVATE_1: u8 = 0xBD;
    r.seek(SeekFrom::Start(at))?;
    let mut w = Window {
        r,
        buf: Vec::new(),
        ended: false,
    };
    let mut out: Vec<u8> = Vec::new();
    let mut o = 0;
    loop {
        // every part of a program stream starts 00 00 01 and what it is
        let code = match w.get(o, 6)? {
            Some(&[0, 0, 1, code, ..]) => code,
            _ => return Ok(None),
        };
        if code == PACK {
            let Some(h) = w.get(o, 14)? else {
                return Ok(None);
            };
            o += match h[4] {
                // MPEG-2: its last byte says how much stuffing follows
                b if b >> 6 == 0b01 => 14 + usize::from(h[13] & 7),
                b if b >> 4 == 0b0010 => 12,
                _ => return Ok(None),
            };
            continue;
        }
        // the others that say their length: system header (BB) and every stream's packet
        if code < 0xBB {
            return Ok(None);
        }
        let len = match w.get(o + 4, 2)? {
            Some(b) => be16(b),
            None => return Ok(None),
        };
        if code == PRIVATE_1 {
            let Some(packet) = w.get(o + 6, len)? else {
                return Ok(None);
            };
            // an MPEG-2 packet's header: two flag bytes, the length of what follows them
            let payload = match packet {
                [a, _, n, rest @ ..] if a >> 6 == 0b10 => rest.get(usize::from(*n)..),
                _ => None,
            };
            if let Some([id, data @ ..]) = payload
                && *id == 0x20 | stream
            {
                out.extend_from_slice(data);
            }
        }
        o += 6 + len;
        // the picture's own size: 16 bits, or 0 and 32 bits (HD DVD's kind)
        let size = match &out[..] {
            [0, 0, a, b, c, d, ..] => u32::from_be_bytes([*a, *b, *c, *d]) as usize,
            [0, 0, ..] | [] | [_] => continue,
            [a, b, ..] => be16(&[*a, *b]),
        };
        // (smaller than its own first fields: not a picture)
        if !(4..=MAX_PICTURE_READ).contains(&size) {
            return Ok(None);
        }
        if out.len() >= size {
            out.truncate(size);
            return Ok(Some(out));
        }
    }
}

#[cfg(test)]
mod tests;
