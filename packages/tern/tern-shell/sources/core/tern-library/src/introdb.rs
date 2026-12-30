// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! IntroDB's open data: where people say episodes' title sequences and end credits are
//! (docs/decisions/0022-up-next-and-skip-intro.md, point 3).
//!
//! - **The whole export, not its API:** [`fetch`] gets the manifest ([`MANIFEST`]) and then
//!   the one file of it used ([`SEGMENTS`]: every time given, gzipped CSV, some 2 MB) from
//!   [`INTRODB_HOST`], so nobody is told what is watched. The file is checked (its length and
//!   its SHA-256 as the manifest has them, then read through once: [`check`]) before it takes
//!   the place of the one kept.
//! - **Kept as it came** ([`Kept`]: one file in the box's cache, beside the pictures), written
//!   as they are (`tern_core::store::save_bytes`: a temporary file flushed and renamed).
//! - **Looked up by reading it once** ([`look_up`], inflated as it is read: [`gunzip`]): the
//!   rows of one show, by its IMDb id. The file comes sorted by id, which [`check`] sees for
//!   itself: only then does the reading stop past the id.
//!
//! When it is fetched is the caller's (`tern-host`'s TMDB thread) and [`Standing`]'s, kept in
//! the store. The data is under the ODbL 1.0; the credit it asks for is
//! `tern_api::library::INTRODB_NOTICE`.

pub mod gunzip;
pub mod sha256;

use std::fmt;
use std::io::{self, BufRead, Read};
use std::path::PathBuf;
use std::time::Duration;

use tern_core::marks::{Part, Segment};

use crate::tmdb::http::{INTRODB_HOST, NetError, Request, Transport};
use gunzip::Gunzip;

/// Where the program keeps the file: the box's cache folder, beside the pictures.
pub const DEFAULT_PATH: &str = "/storage/.cache/tern-shell/introdb/segments.csv.gz";
/// The host's folder of the newest export, the manifest there and the file of it that is used.
const FOLDER: &str = "/latest/";
pub const MANIFEST: &str = "manifest.json";
pub const SEGMENTS: &str = "segments.csv.gz";
/// The file is at most this large, and at most this once inflated.
pub const MAX_PACKED: usize = 16 << 20;
pub const MAX_UNPACKED: u64 = 128 << 20;
/// The manifest is at most this large (it is less than 1 KB).
const MAX_MANIFEST: usize = 64 << 10;
/// A row is at most this long (they are some 70 bytes).
const MAX_LINE: usize = 4096;
/// The most rows of one show taken.
const MAX_ROWS: usize = 20_000;

/// Fetched again a week after it was, and tried again a day after a failure (s).
pub const WEEK: i64 = 7 * DAY;
pub const DAY: i64 = 24 * 3600;

/// Where the data kept stands (`Library::introdb`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Standing {
    /// When it was fetched (s since the epoch), the file's length and whether it is sorted.
    pub fetched: Option<i64>,
    pub bytes: u64,
    pub sorted: bool,
    /// When fetching it last failed, if it did since.
    pub failed: Option<i64>,
}

impl Standing {
    /// Whether to fetch it at `now`: never fetched, a week ago, or the file isn't the one
    /// fetched (`kept`: its length; the cache was emptied), but not within a day of a
    /// failure. (A time in the future is another clock's: it counts as long ago once it is
    /// further off than the wait.)
    pub fn due(&self, now: i64, kept: Option<u64>) -> bool {
        let within = |at: Option<i64>, wait: i64| at.is_some_and(|at| (now - at).abs() < wait);
        if within(self.failed, DAY) {
            return false;
        }
        !within(self.fetched, WEEK) || kept != Some(self.bytes)
    }

    /// The store's text of it: the four in order, `-` for none.
    pub fn text(&self) -> String {
        let at = |t: Option<i64>| t.map_or("-".to_string(), |t| t.to_string());
        format!(
            "{} {} {} {}",
            at(self.fetched),
            self.bytes,
            u8::from(self.sorted),
            at(self.failed)
        )
    }

    /// What [`Standing::text`] wrote; anything else is a file never fetched.
    pub fn parse(text: &str) -> Standing {
        let mut parts = text.split(' ');
        let mut next = || parts.next().unwrap_or_default();
        Standing {
            fetched: next().parse().ok(),
            bytes: next().parse().unwrap_or(0),
            sorted: next() == "1",
            failed: next().parse().ok(),
        }
    }
}

/// The file kept on the box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub path: PathBuf,
}

impl Kept {
    pub fn new(path: impl Into<PathBuf>) -> Kept {
        Kept { path: path.into() }
    }

    /// Its length; none when it isn't there.
    pub fn len(&self) -> Option<u64> {
        tern_core::readonly::MediaFile::open(&self.path)
            .and_then(|f| f.len())
            .ok()
    }

    pub fn is_empty(&self) -> bool {
        self.len().is_none_or(|n| n == 0)
    }

    /// Every time given for the show `imdb`; none when the file isn't there. `standing` says
    /// whether the file is sorted, if it is the one it speaks of.
    pub fn look_up(&self, imdb: &str, standing: &Standing) -> io::Result<Vec<Segment>> {
        let file = match tern_core::readonly::MediaFile::open(&self.path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let sorted = standing.sorted && file.len()? == standing.bytes;
        look_up(file, imdb, sorted)
    }
}

/// Which columns the fields used are in (the first is the title's IMDb id).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Columns {
    film: usize,
    season: usize,
    episode: usize,
    part: usize,
    start: usize,
    end: usize,
}

impl Columns {
    /// From the file's first line, by their names: columns added later change nothing.
    fn of(header: &[u8]) -> Option<Columns> {
        let names: Vec<&str> = std::str::from_utf8(header).ok()?.split(',').collect();
        let at = |name: &str| names.iter().position(|n| *n == name);
        if at("imdb_id") != Some(0) {
            return None;
        }
        Some(Columns {
            film: at("is_movie")?,
            season: at("season")?,
            episode: at("episode")?,
            part: at("segment")?,
            start: at("start_ms")?,
            end: at("end_ms")?,
        })
    }

    /// A row's time: an episode's title sequence or end credits; none for a film's, for the
    /// parts not used (a recap, what comes after the credits), and for a row not understood.
    fn segment(&self, line: &[u8]) -> Option<Segment> {
        let mut fields = [""; 16];
        for (to, f) in fields
            .iter_mut()
            .zip(std::str::from_utf8(line).ok()?.split(','))
        {
            *to = f;
        }
        let field = |at: usize| fields.get(at).copied().unwrap_or_default();
        let ms = |at: usize| field(at).parse().ok().map(Duration::from_millis);
        if field(self.film) != "f" {
            return None;
        }
        Some(Segment {
            season: field(self.season).parse().ok()?,
            episode: field(self.episode).parse().ok()?,
            part: match field(self.part) {
                "intro" => Part::Intro,
                "outro" => Part::Credits,
                _ => return None,
            },
            start: ms(self.start)?,
            end: ms(self.end)?,
        })
    }
}

/// The lines of `from` given to `each` in turn, without their ends, until it says to stop
/// (false) or none is left.
fn lines(mut from: impl BufRead, mut each: impl FnMut(&[u8]) -> bool) -> io::Result<()> {
    // a line that goes on in the next piece
    let mut begun: Vec<u8> = Vec::new();
    let line = |l: &[u8]| l.strip_suffix(b"\r").unwrap_or(l).to_owned();
    loop {
        let piece = from.fill_buf()?;
        if piece.is_empty() {
            if !begun.is_empty() {
                each(&line(&begun));
            }
            return Ok(());
        }
        let len = piece.len();
        let mut rest = piece;
        while let Some(end) = rest.iter().position(|b| *b == b'\n') {
            let (this, after) = rest.split_at(end);
            rest = &after[1..];
            let go_on = if begun.is_empty() {
                each(this.strip_suffix(b"\r").unwrap_or(this))
            } else {
                begun.extend_from_slice(this);
                let whole = line(&begun);
                begun.clear();
                each(&whole)
            };
            if !go_on {
                return Ok(());
            }
        }
        if begun.len() + rest.len() > MAX_LINE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "a row longer than any is",
            ));
        }
        begun.extend_from_slice(rest);
        from.consume(len);
    }
}

fn no_columns() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "its columns aren't those known")
}

/// A row's title.
fn id_of(line: &[u8]) -> &[u8] {
    line.split(|b| *b == b',').next().unwrap_or_default()
}

/// Every time `file` (as it was fetched) gives for the episodes of the show `imdb`, read
/// through once; past the show's own only if the file isn't `sorted` by its titles.
pub fn look_up(file: impl Read, imdb: &str, sorted: bool) -> io::Result<Vec<Segment>> {
    let (mut header, mut columns) = (true, None);
    let mut found = Vec::new();
    lines(Gunzip::new(file, MAX_UNPACKED), |line| {
        if std::mem::take(&mut header) {
            columns = Columns::of(line);
            return columns.is_some();
        }
        let Some(known) = &columns else {
            return false;
        };
        match id_of(line).cmp(imdb.as_bytes()) {
            std::cmp::Ordering::Equal => {
                found.extend(known.segment(line));
                found.len() < MAX_ROWS
            }
            std::cmp::Ordering::Greater => !sorted,
            std::cmp::Ordering::Less => true,
        }
    })?;
    columns.map(|_| found).ok_or_else(no_columns)
}

/// What a file read through is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Checked {
    /// The rows used, of all there are.
    pub used: u64,
    pub rows: u64,
    /// The rows are in their titles' order.
    pub sorted: bool,
}

/// Reads a file fetched through to its end: it inflates, whole and within [`MAX_UNPACKED`],
/// its columns are those known, and it has rows to use.
pub fn check(packed: &[u8]) -> io::Result<Checked> {
    let (mut header, mut columns) = (true, None);
    let mut c = Checked {
        used: 0,
        rows: 0,
        sorted: true,
    };
    let mut last: Vec<u8> = Vec::new();
    lines(Gunzip::new(packed, MAX_UNPACKED), |line| {
        if std::mem::take(&mut header) {
            columns = Columns::of(line);
            return columns.is_some();
        }
        let Some(known) = &columns else {
            return false;
        };
        c.rows += 1;
        c.used += u64::from(known.segment(line).is_some());
        let id = id_of(line);
        if id != last {
            c.sorted &= *last < *id;
            last.clear();
            last.extend_from_slice(id);
        }
        true
    })?;
    if columns.is_none() {
        return Err(no_columns());
    }
    if c.used == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "it has no rows to use",
        ));
    }
    Ok(c)
}

/// Why the data wasn't fetched. Its text is for the journal.
#[derive(Debug)]
pub enum Failure {
    Net(NetError),
    /// Not a 200.
    Status(u16),
    /// The manifest isn't one, or doesn't have the file.
    Manifest(&'static str),
    /// The file isn't the manifest's, or not what is known.
    File(String),
    /// It can't be written.
    Keep(io::Error),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Net(e) => write!(f, "{e}"),
            Failure::Status(s) => write!(f, "answered {s}"),
            Failure::Manifest(why) => write!(f, "its manifest: {why}"),
            Failure::File(why) => write!(f, "its file: {why}"),
            Failure::Keep(e) => write!(f, "can't be kept: {e}"),
        }
    }
}

/// What the manifest says of [`SEGMENTS`].
#[derive(Clone, Debug, PartialEq, Eq)]
struct Listed {
    bytes: usize,
    sha256: String,
}

fn listed(manifest: &[u8]) -> Result<Listed, &'static str> {
    if manifest.len() > MAX_MANIFEST {
        return Err("too large");
    }
    let m = tern_core::json::parse(manifest).map_err(|_| "not JSON")?;
    let files = m.get("files").ok_or("no files in it")?;
    let named =
        |f: &&tern_core::json::Value| f.get("name").and_then(|n| n.as_str()) == Some(SEGMENTS);
    let file = files
        .items()
        .iter()
        .find(named)
        .ok_or("the file isn't in it")?;
    let bytes = file
        .get("bytes")
        .and_then(|b| b.as_i64())
        .and_then(|b| usize::try_from(b).ok())
        .ok_or("no length of the file")?;
    if bytes > MAX_PACKED {
        return Err("the file is too large");
    }
    let sha256 = file
        .get("sha256")
        .and_then(|s| s.as_str())
        .filter(|s| s.len() == 64)
        .ok_or("no checksum of the file")?;
    Ok(Listed {
        bytes,
        sha256: sha256.to_string(),
    })
}

fn get(net: &mut dyn Transport, name: &str) -> Result<Vec<u8>, Failure> {
    let answer = net
        .get(&Request {
            host: INTRODB_HOST,
            target: format!("{FOLDER}{name}"),
            bearer: None,
            api_key: None,
            accept: "*/*",
            body: None,
        })
        .map_err(Failure::Net)?;
    if answer.status != 200 {
        return Err(Failure::Status(answer.status));
    }
    Ok(answer.body)
}

/// Fetches the data and puts it in the place of what is `kept`, once it is known to be whole
/// and what it was: what it is, and its length. `go_on` is asked before each of the two
/// requests, and before the file is replaced: false, and nothing is changed (none).
pub fn fetch(
    net: &mut dyn Transport,
    kept: &Kept,
    go_on: &mut dyn FnMut() -> bool,
) -> Result<Option<(Checked, u64)>, Failure> {
    if !go_on() {
        return Ok(None);
    }
    let listed = listed(&get(net, MANIFEST)?).map_err(Failure::Manifest)?;
    if !go_on() {
        return Ok(None);
    }
    let file = get(net, SEGMENTS)?;
    if file.len() != listed.bytes {
        return Err(Failure::File(format!(
            "{} bytes, not the manifest's {}",
            file.len(),
            listed.bytes
        )));
    }
    if !sha256::is(&file, &listed.sha256) {
        return Err(Failure::File("not the manifest's checksum".into()));
    }
    let checked = check(&file).map_err(|e| Failure::File(e.to_string()))?;
    if !go_on() {
        return Ok(None);
    }
    tern_core::store::save_bytes(&kept.path, &file).map_err(Failure::Keep)?;
    Ok(Some((checked, file.len() as u64)))
}

#[cfg(test)]
mod tests;
