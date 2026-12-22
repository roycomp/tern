// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! When the cues of a film's own subtitle tracks start, read from the file's index alone: what
//! a subtitle got online is checked against (docs/decisions/0021-subtitles-found-online.md,
//! point 7). Pure: a reader of its own for the few Matroska elements it needs, so that it reads
//! no more than them and can be tested anywhere.
//!
//! Matroska lists in its Cues element, for each track, the times of the blocks a player can
//! start at; for subtitle tracks that is every block (the format asks for it, and mkvmerge has
//! written it for years). So a film's thousands of cue times are in one element of a megabyte
//! or two, at the file's end mostly, found through the SeekHead at its start. The film's
//! clusters are never read.
//!
//! [`read`] gives every subtitle track that has times there, [`reference`] the one to compare
//! with. *Not available* ([`Unavailable`]) is a normal answer: a file that isn't Matroska, one
//! whose index has no subtitle tracks (older programs wrote none), one that needs more than the
//! [`Limits`]. Nothing is guessed then, and nothing else of the file is read.
//!
//! **Costs:** a handle of its own ([`MediaFile`], read-only), some ten small reads and one of
//! the index; at most [`Limits::bytes`], and no new read after [`Limits::time`]. One read a
//! share is slow to answer can take longer, so it is for a thread that may wait: never the
//! player's.
//!
//! **The times** are the file's own (µs, as a packet's and as a subtitle file's; the player's
//! position counts from the file's start time, mostly 0). In a track of pictures each change
//! of the screen has one: most times a picture is taken off are among them.

use std::collections::BTreeMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::language;
use crate::readonly::MediaFile;

/// What a read may cost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub bytes: u64,
    /// After this long no further read is made.
    pub time: Duration,
}

impl Default for Limits {
    /// 24 MB (a long film with 30 subtitle tracks has an index of about 3) and 5 s.
    fn default() -> Limits {
        Limits {
            bytes: 24 << 20,
            time: Duration::from_secs(5),
        }
    }
}

/// Why there are no times.
#[derive(Debug)]
pub enum Unavailable {
    /// Not a Matroska file.
    NotMatroska,
    /// It has no index, or none with a subtitle track in it.
    NoIndex,
    /// More than the [`Limits`] allow.
    TooMuch,
    /// What it says of itself doesn't hold together (cut short, damaged).
    Damaged,
    Io(io::Error),
}

impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unavailable::NotMatroska => f.write_str("not a Matroska file"),
            Unavailable::NoIndex => f.write_str("no subtitle times in the file's index"),
            Unavailable::TooMuch => f.write_str("the file's index takes too much reading"),
            Unavailable::Damaged => f.write_str("the file's index is damaged or cut short"),
            Unavailable::Io(e) => write!(f, "the file can't be read: {e}"),
        }
    }
}

impl std::error::Error for Unavailable {}

impl From<io::Error> for Unavailable {
    fn from(e: io::Error) -> Unavailable {
        match e.kind() {
            io::ErrorKind::UnexpectedEof => Unavailable::Damaged,
            _ => Unavailable::Io(e),
        }
    }
}

/// A subtitle track's times.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackTimes {
    /// ISO 639-2/T; empty when the file doesn't say.
    pub language: String,
    pub title: String,
    pub forced: bool,
    pub hearing_impaired: bool,
    /// Pictures (PGS, VobSub, DVB), not text.
    pub pictures: bool,
    /// When its cues start (module comment), µs, in order, each once.
    pub starts_us: Vec<i64>,
}

/// The subtitle tracks of the film at `path` that have times in its index, in the file's
/// order.
pub fn read(path: &Path, limits: Limits) -> Result<Vec<TrackTimes>, Unavailable> {
    read_from(MediaFile::open(path)?, limits)
}

/// Fewer cues than this say little of a film's timing (a forced track that isn't marked so).
const MIN_REFERENCE: usize = 50;

/// Of `tracks`, the one to compare a subtitle in `language` with: a full one (not forced, not
/// a commentary's, with at least half the cues of the longest of its kind), in that language
/// before another (a translation follows the same speech, cut a little otherwise), text before
/// pictures, one that isn't for the hearing impaired first, then the longest.
pub fn reference<'a>(tracks: &'a [TrackTimes], language: &str) -> Option<&'a TrackTimes> {
    let wanted = language::canonical(language);
    let longest = |pictures: bool| {
        let same = tracks
            .iter()
            .filter(|t| t.pictures == pictures && !t.forced);
        same.map(|t| t.starts_us.len()).max().unwrap_or(0)
    };
    let (texts, pictures) = (longest(false), longest(true));
    tracks
        .iter()
        .filter(|t| {
            let n = t.starts_us.len();
            let most = if t.pictures { pictures } else { texts };
            !t.forced
                && n >= MIN_REFERENCE
                && n >= most.div_ceil(2)
                && !t.title.to_lowercase().contains("comment")
        })
        .min_by_key(|t| {
            (
                wanted.as_deref() != Some(t.language.as_str()),
                t.pictures,
                t.hearing_impaired,
                std::cmp::Reverse(t.starts_us.len()),
            )
        })
}

// --- the Matroska elements read (RFC 9559; the ids as FFmpeg's libavformat/matroska.h has them) ---

mod id {
    pub const EBML: u32 = 0x1A45_DFA3;
    pub const DOC_TYPE: u32 = 0x4282;
    pub const SEGMENT: u32 = 0x1853_8067;
    pub const SEEK_HEAD: u32 = 0x114D_9B74;
    pub const SEEK: u32 = 0x4DBB;
    pub const SEEK_ID: u32 = 0x53AB;
    pub const SEEK_POSITION: u32 = 0x53AC;
    pub const INFO: u32 = 0x1549_A966;
    pub const TIMESTAMP_SCALE: u32 = 0x2A_D7B1;
    pub const TRACKS: u32 = 0x1654_AE6B;
    pub const TRACK_ENTRY: u32 = 0xAE;
    pub const TRACK_NUMBER: u32 = 0xD7;
    pub const TRACK_TYPE: u32 = 0x83;
    pub const CODEC_ID: u32 = 0x86;
    pub const LANGUAGE: u32 = 0x22_B59C;
    pub const LANGUAGE_BCP47: u32 = 0x22_B59D;
    pub const NAME: u32 = 0x536E;
    pub const FLAG_FORCED: u32 = 0x55AA;
    pub const FLAG_HEARING_IMPAIRED: u32 = 0x55AB;
    pub const CLUSTER: u32 = 0x1F43_B675;
    pub const CUES: u32 = 0x1C53_BB6B;
    pub const CUE_POINT: u32 = 0xBB;
    pub const CUE_TIME: u32 = 0xB3;
    pub const CUE_TRACK_POSITIONS: u32 = 0xB7;
    pub const CUE_TRACK: u32 = 0xF7;
}

const SUBTITLE_TRACK: u64 = 0x11;
/// The largest header elements read (SeekHead and Info are a few hundred bytes, Tracks a few
/// kilobytes: decoder headers).
const MAX_HEAD: u64 = 1 << 20;
const MAX_TRACKS_SIZE: u64 = 4 << 20;
/// Elements looked at before the first cluster.
const MAX_TOP: usize = 64;
/// Subtitle tracks taken, and times of one.
const MAX_TRACKS: usize = 128;
const MAX_STARTS: usize = 100_000;
/// Times past this are not a film's (an index written in the wrong unit).
const MAX_TIME_US: i128 = 48 * 3600 * 1_000_000;
/// The longest tick taken, in ns: a second (files have a millisecond, some 10 or 20 µs).
const MAX_SCALE: u64 = 1_000_000_000;
/// One read's size: the time is looked at between two.
const CHUNK: usize = 256 << 10;

/// An element's id at the start of `b`, and its length in bytes.
fn read_id(b: &[u8]) -> Option<(u32, usize)> {
    let len = b.first()?.leading_zeros() as usize + 1;
    if len > 4 {
        return None;
    }
    let id = b.get(..len)?.iter().fold(0, |v, &x| v << 8 | u32::from(x));
    Some((id, len))
}

/// An element's size at the start of `b` (none: unknown, up to its parent's end), and the
/// size's own length in bytes.
fn read_size(b: &[u8]) -> Option<(Option<u64>, usize)> {
    let len = b.first()?.leading_zeros() as usize + 1;
    if len > 8 {
        return None;
    }
    let raw = b.get(..len)?.iter().fold(0, |v, &x| v << 8 | u64::from(x));
    let mask = (1u64 << (7 * len)) - 1;
    let size = raw & mask;
    Some(((size != mask).then_some(size), len))
}

/// The elements in a parent's bytes; it ends at the first that doesn't fit in them.
struct Elements<'a>(&'a [u8]);

impl<'a> Iterator for Elements<'a> {
    type Item = (u32, &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        let (id, a) = read_id(self.0)?;
        let (size, b) = read_size(self.0.get(a..)?)?;
        let rest = self.0.get(a + b..)?;
        let size = usize::try_from(size?).ok()?;
        let (data, after) = rest.split_at_checked(size)?;
        self.0 = after;
        Some((id, data))
    }
}

/// An unsigned integer's value (0 to 8 bytes).
fn uint(b: &[u8]) -> Option<u64> {
    (b.len() <= 8).then(|| b.iter().fold(0, |v, &x| v << 8 | u64::from(x)))
}

/// A string's text: up to its first zero byte.
fn text(b: &[u8]) -> String {
    let end = b.iter().position(|&x| x == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end.min(4096)]).into_owned()
}

/// The file, read within the limits.
struct Source<R> {
    r: R,
    len: u64,
    left: u64,
    end: Instant,
}

impl<R: Read + Seek> Source<R> {
    fn bytes(&mut self, at: u64, n: u64) -> Result<Vec<u8>, Unavailable> {
        if at.checked_add(n).is_none_or(|end| end > self.len) {
            return Err(Unavailable::Damaged);
        }
        self.left = self.left.checked_sub(n).ok_or(Unavailable::TooMuch)?;
        let n = usize::try_from(n).map_err(|_| Unavailable::TooMuch)?;
        self.r.seek(SeekFrom::Start(at))?;
        let mut out = vec![0; n];
        for part in out.chunks_mut(CHUNK) {
            if Instant::now() >= self.end {
                return Err(Unavailable::TooMuch);
            }
            self.r.read_exact(part)?;
        }
        Ok(out)
    }

    /// The element at `at`: its id, its size when known, and where its data starts.
    fn header(&mut self, at: u64) -> Result<(u32, Option<u64>, u64), Unavailable> {
        // an id is 4 bytes at most, a size 8
        let head = self.bytes(at, self.len.saturating_sub(at).min(12))?;
        let (id, a) = read_id(&head).ok_or(Unavailable::Damaged)?;
        let (size, b) = head
            .get(a..)
            .and_then(read_size)
            .ok_or(Unavailable::Damaged)?;
        Ok((id, size, at + (a + b) as u64))
    }

    /// The data of the element `id` at `at`, `max` bytes at most.
    fn element(&mut self, id: u32, at: u64, max: u64) -> Result<Vec<u8>, Unavailable> {
        let (found, size, data) = self.header(at)?;
        let size = size.filter(|_| found == id).ok_or(Unavailable::Damaged)?;
        if size > max {
            return Err(Unavailable::TooMuch);
        }
        self.bytes(data, size)
    }
}

/// Where the elements needed are.
#[derive(Default)]
struct Places {
    info: Option<u64>,
    tracks: Option<u64>,
    cues: Option<u64>,
    /// A SeekHead named by the first (mkvmerge's at the end of a file changed in place).
    more: Option<u64>,
}

impl Places {
    fn all(&self) -> bool {
        self.info.is_some() && self.tracks.is_some() && self.cues.is_some()
    }

    /// Notes `id` at `at`; the first place known stays.
    fn note(&mut self, id: u32, at: u64) {
        let place = match id {
            id::INFO => &mut self.info,
            id::TRACKS => &mut self.tracks,
            id::CUES => &mut self.cues,
            id::SEEK_HEAD => &mut self.more,
            _ => return,
        };
        place.get_or_insert(at);
    }

    /// Notes what a SeekHead lists; its positions count from the segment's data, `base`.
    fn seek_head(&mut self, data: &[u8], base: u64) {
        for (_, seek) in Elements(data).filter(|(i, _)| *i == id::SEEK) {
            let (mut what, mut at) = (None, None);
            for (i, d) in Elements(seek) {
                match i {
                    id::SEEK_ID => what = read_id(d).map(|(v, _)| v),
                    id::SEEK_POSITION => at = uint(d).and_then(|p| base.checked_add(p)),
                    _ => {}
                }
            }
            if let (Some(what), Some(at)) = (what, at) {
                self.note(what, at);
            }
        }
    }
}

/// A subtitle track's entry: its number and what it says of itself.
fn track(entry: &[u8]) -> Option<(u64, TrackTimes)> {
    let (mut number, mut kind, mut codec) = (None, 0, String::new());
    // the format's default when the element is missing
    let mut lang = "eng".to_string();
    let mut bcp47 = None;
    let mut t = TrackTimes::default();
    for (i, d) in Elements(entry) {
        match i {
            id::TRACK_NUMBER => number = uint(d),
            id::TRACK_TYPE => kind = uint(d)?,
            id::CODEC_ID => codec = text(d),
            id::LANGUAGE => lang = text(d),
            id::LANGUAGE_BCP47 => bcp47 = Some(text(d)),
            id::NAME => t.title = crate::tag::clean(&text(d), 64),
            id::FLAG_FORCED => t.forced = uint(d)? != 0,
            id::FLAG_HEARING_IMPAIRED => t.hearing_impaired = uint(d)? != 0,
            _ => {}
        }
    }
    t.language = language::canonical(&bcp47.unwrap_or(lang)).unwrap_or_default();
    t.pictures = ["S_HDMV/PGS", "S_VOBSUB", "S_DVBSUB", "S_IMAGE"]
        .iter()
        .any(|p| codec.starts_with(p));
    (kind == SUBTITLE_TRACK).then_some((number?, t))
}

/// [`read`] from an open file.
pub fn read_from<R: Read + Seek>(mut r: R, limits: Limits) -> Result<Vec<TrackTimes>, Unavailable> {
    let len = r.seek(SeekFrom::End(0))?;
    let mut src = Source {
        r,
        len,
        left: limits.bytes,
        end: Instant::now() + limits.time,
    };
    let (found, size, data) = match src.header(0) {
        Err(Unavailable::Damaged) => return Err(Unavailable::NotMatroska),
        other => other?,
    };
    let size = size.filter(|s| found == id::EBML && *s <= 4096);
    let size = size.ok_or(Unavailable::NotMatroska)?;
    let head = src.bytes(data, size)?;
    // a missing type is "matroska" by the format's default
    let kind = Elements(&head).find(|(i, _)| *i == id::DOC_TYPE);
    if kind.is_some_and(|(_, d)| !matches!(text(d).as_str(), "matroska" | "webm")) {
        return Err(Unavailable::NotMatroska);
    }
    let (found, _, base) = src.header(data + size)?;
    if found != id::SEGMENT {
        return Err(Unavailable::Damaged);
    }

    // the elements before the first cluster, then what the SeekHeads name
    let mut places = Places::default();
    let mut at = base;
    for _ in 0..MAX_TOP {
        if places.all() || at >= len {
            break;
        }
        let (i, size, data) = src.header(at)?;
        match (i, size) {
            (id::CLUSTER, _) | (_, None) => break,
            (id::SEEK_HEAD, Some(n)) if n <= MAX_HEAD => {
                let d = src.bytes(data, n)?;
                places.seek_head(&d, base);
            }
            _ => places.note(i, at),
        }
        let Some(next) = size.and_then(|n| data.checked_add(n)) else {
            break;
        };
        at = next;
    }
    if !places.all()
        && let Some(more) = places.more
    {
        let d = src.element(id::SEEK_HEAD, more, MAX_HEAD)?;
        places.seek_head(&d, base);
    }
    let (Some(tracks), Some(cues)) = (places.tracks, places.cues) else {
        return Err(Unavailable::NoIndex);
    };

    let entries = src.element(id::TRACKS, tracks, MAX_TRACKS_SIZE)?;
    let subtitles: Vec<(u64, TrackTimes)> = Elements(&entries)
        .filter(|(i, _)| *i == id::TRACK_ENTRY)
        .filter_map(|(_, d)| track(d))
        .take(MAX_TRACKS)
        .collect();
    if subtitles.is_empty() {
        return Err(Unavailable::NoIndex);
    }
    // ns a tick: a millisecond unless the file says otherwise
    let scale = match places.info {
        Some(at) => {
            let info = src.element(id::INFO, at, MAX_HEAD)?;
            let v = Elements(&info).find(|(i, _)| *i == id::TIMESTAMP_SCALE);
            v.and_then(|(_, d)| uint(d)).filter(|v| *v > 0)
        }
        None => None,
    }
    .unwrap_or(1_000_000);
    if scale > MAX_SCALE {
        return Err(Unavailable::Damaged);
    }

    let index = src.element(id::CUES, cues, limits.bytes)?;
    times(&index, scale, subtitles)
}

/// The Cues element's times, given to the tracks they are of.
fn times(
    index: &[u8],
    scale: u64,
    subtitles: Vec<(u64, TrackTimes)>,
) -> Result<Vec<TrackTimes>, Unavailable> {
    let mut by_number = BTreeMap::new();
    let mut tracks = Vec::with_capacity(subtitles.len());
    for (number, t) in subtitles {
        by_number.entry(number).or_insert(tracks.len());
        tracks.push(t);
    }
    for (_, point) in Elements(index).filter(|(i, _)| *i == id::CUE_POINT) {
        let time = Elements(point).find(|(i, _)| *i == id::CUE_TIME);
        let us = time
            .and_then(|(_, d)| uint(d))
            .and_then(|t| i128::from(t).checked_mul(i128::from(scale)))
            .map(|ns| ns / 1000)
            .filter(|us| (0..=MAX_TIME_US).contains(us))
            .and_then(|us| i64::try_from(us).ok());
        let Some(us) = us else {
            continue;
        };
        for (_, pos) in Elements(point).filter(|(i, _)| *i == id::CUE_TRACK_POSITIONS) {
            let number = Elements(pos)
                .find(|(i, _)| *i == id::CUE_TRACK)
                .and_then(|(_, d)| uint(d));
            if let Some(&k) = number.and_then(|n| by_number.get(&n))
                && tracks[k].starts_us.len() < MAX_STARTS
            {
                tracks[k].starts_us.push(us);
            }
        }
    }
    for t in &mut tracks {
        t.starts_us.sort_unstable();
        t.starts_us.dedup();
    }
    tracks.retain(|t| !t.starts_us.is_empty());
    if tracks.is_empty() {
        return Err(Unavailable::NoIndex);
    }
    Ok(tracks)
}

#[cfg(test)]
mod tests;
