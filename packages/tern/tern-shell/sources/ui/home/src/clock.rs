// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The time of day where the box is, for Home's clock and the player's "ends at", and the
//! day it is there ([`Today`]), for when a series' next episode comes: the system's clock
//! and the time zone the system is set to (`/etc/localtime`, a TZif file, RFC 8536: its
//! transitions, and past the last of them its footer's rule, `M` dates only).
//! A file that can't be read, is larger than any zone's, or isn't one, is UTC: each count
//! its header gives is held against the file's length before anything is read or kept by
//! it. The zone is read again every few seconds, so a change of it (tern-timezone's, once
//! the network is up) shows by itself.

use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tern_api::library::Date;

const ZONE_FILE: &str = "/etc/localtime";
const RELOAD: Duration = Duration::from_secs(20);
/// The most read of a zone file: a real one is a few KB (the largest of tzdata's, under 4).
const ZONE_MAX: u64 = 64 * 1024;
/// The last moment a day is told of (the end of the year 9999): no sum on it overflows.
const LAST: i64 = 253_402_300_799;
/// A TZif header's length: magic, version, 15 reserved bytes, six counts.
const HEADER: usize = 44;

/// A rule for the years after a zone's last transition (the footer's POSIX `TZ` string).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rule {
    std: i32,
    /// Daylight time: its offset, and when it starts and ends (month, week, weekday, the
    /// local second of the day).
    dst: Option<(i32, [i32; 4], [i32; 4])>,
}

/// A time zone: its offsets from UTC in seconds, east positive.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Zone {
    /// When each offset starts (seconds since 1970, UTC), in order.
    transitions: Vec<(i64, i32)>,
    /// The offset before the first of them.
    first: i32,
    rule: Option<Rule>,
}

fn be32(d: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_be_bytes(
        d.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn be64(d: &[u8], at: usize) -> Option<i64> {
    Some(i64::from_be_bytes(
        d.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

/// One data block of a TZif file: its header's counts, held against the file.
#[derive(Clone, Copy, Debug)]
struct Block {
    /// Where its data starts (just past its header).
    at: usize,
    /// Each transition time's width: 4 bytes (version 1's block) or 8.
    wide: usize,
    times: usize,
    types: usize,
    /// Just past its data: the next header, or the footer.
    end: usize,
}

impl Block {
    /// The block whose header is at `h`; none unless the header and all the data it counts
    /// are within `d` (every sum checked, so no count, however large, is trusted).
    fn at(d: &[u8], h: usize, wide: usize) -> Option<Block> {
        if d.get(h..h.checked_add(4)?)? != b"TZif" {
            return None;
        }
        let count = |n: usize| -> Option<usize> {
            usize::try_from(u32::try_from(be32(d, h + 20 + 4 * n)?).ok()?).ok()
        };
        // the counts: UT/local indicators, standard/wall indicators, leap seconds,
        // transitions, types, abbreviation bytes
        let (isut, isstd, leap) = (count(0)?, count(1)?, count(2)?);
        let (times, types, chars) = (count(3)?, count(4)?, count(5)?);
        let at = h.checked_add(HEADER)?;
        let len = [
            times.checked_mul(wide.checked_add(1)?)?,
            types.checked_mul(6)?,
            chars,
            leap.checked_mul(wide.checked_add(4)?)?,
            isstd,
            isut,
        ]
        .into_iter()
        .try_fold(0usize, usize::checked_add)?;
        let end = at.checked_add(len)?;
        (end <= d.len()).then_some(Block {
            at,
            wide,
            times,
            types,
            end,
        })
    }
}

/// Days from 1970-01-01 to the civil date (the proleptic Gregorian calendar).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date (year, month, day) of a day counted from 1970-01-01.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(mp >= 10), m, d)
}

/// The year of a day counted from 1970-01-01.
fn year_of(days: i64) -> i64 {
    civil(days).0
}

/// A day, counted from 1970-01-01.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Day(pub i64);

impl Day {
    /// A date's.
    pub fn of(d: Date) -> Day {
        Day(days_from_civil(
            i64::from(d.year),
            i64::from(d.month),
            i64::from(d.day),
        ))
    }

    /// Its date (one no [`Date`] holds, thousands of years off: the nearest it does).
    pub fn date(self) -> Date {
        let (y, m, d) = civil(self.0);
        Date {
            year: u16::try_from(y.max(0)).unwrap_or(u16::MAX),
            month: u8::try_from(m).unwrap_or(1),
            day: u8::try_from(d).unwrap_or(1),
        }
    }

    /// Its weekday, 0 Sunday to 6 Saturday.
    pub fn weekday(self) -> usize {
        // 1970-01-01 was a Thursday (4)
        usize::try_from((self.0 + 4).rem_euclid(7)).unwrap_or(0)
    }
}

/// The day it is where the box is, and the zone it is in: what a moment's day there is told
/// by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Today {
    pub day: Day,
    zone: Arc<Zone>,
}

impl Today {
    /// The day it is in `zone` at `t` (seconds since 1970, UTC).
    pub fn at(t: i64, zone: Arc<Zone>) -> Today {
        Today {
            day: zone.day(t),
            zone,
        }
    }

    /// The day `t` (seconds since 1970, UTC) falls on where the box is.
    pub fn day_of(&self, t: u64) -> Day {
        self.zone.day(i64::try_from(t).unwrap_or(LAST).min(LAST))
    }

    /// The second of that day there.
    pub fn second_of(&self, t: u64) -> u32 {
        let t = i64::try_from(t).unwrap_or(LAST).min(LAST);
        let local = t + i64::from(self.zone.offset(t));
        u32::try_from(local.rem_euclid(86_400)).unwrap_or(0)
    }
}

/// The day (from 1970-01-01) of an `Mm.w.d` date in `year`: weekday `d` (0 Sunday) of week
/// `w` (5: the last) of month `m`.
fn rule_day(year: i64, [m, w, d, _]: [i32; 4]) -> i64 {
    let first = days_from_civil(year, i64::from(m), 1);
    // 1970-01-01 was a Thursday (4)
    let weekday = (first + 4).rem_euclid(7);
    let mut day = first + (i64::from(d) - weekday).rem_euclid(7) + 7 * (i64::from(w) - 1);
    let next = if m == 12 {
        days_from_civil(year + 1, 1, 1)
    } else {
        days_from_civil(year, i64::from(m) + 1, 1)
    };
    while day >= next {
        day -= 7;
    }
    day
}

/// `[+-]hh[:mm[:ss]]` at the start of `s`: the seconds, and what follows.
fn hms(s: &str) -> Option<(i32, &str)> {
    let (sign, mut rest) = match s.as_bytes().first()? {
        b'-' => (-1, &s[1..]),
        b'+' => (1, &s[1..]),
        _ => (1, s),
    };
    let mut total = 0;
    for (n, unit) in [3600, 60, 1].into_iter().enumerate() {
        if n > 0 {
            match rest.strip_prefix(':') {
                Some(r) => rest = r,
                None => break,
            }
        }
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 || digits > 3 {
            return None;
        }
        total += rest[..digits].parse::<i32>().ok()? * unit;
        rest = &rest[digits..];
    }
    Some((sign * total, rest))
}

/// A zone's name at the start of `s` (letters, or anything in `<>`): what follows it.
fn name(s: &str) -> Option<&str> {
    if let Some(r) = s.strip_prefix('<') {
        return r.split_once('>').map(|(_, rest)| rest);
    }
    let n = s.bytes().take_while(u8::is_ascii_alphabetic).count();
    (n >= 3).then(|| &s[n..])
}

/// `Mm.w.d[/time]`: month, week, weekday and the local second of the day (02:00 unsaid).
fn date(s: &str) -> Option<[i32; 4]> {
    let (day, time) = match s.split_once('/') {
        Some((d, t)) => (d, hms(t)?.0),
        None => (s, 7200),
    };
    let mut parts = day.strip_prefix('M')?.split('.');
    let m: i32 = parts.next()?.parse().ok()?;
    let w: i32 = parts.next()?.parse().ok()?;
    let d: i32 = parts.next()?.parse().ok()?;
    ((1..=12).contains(&m) && (1..=5).contains(&w) && (0..=6).contains(&d))
        .then_some([m, w, d, time])
}

/// A POSIX `TZ` string (`CET-1CEST,M3.5.0,M10.5.0/3`). Its offsets count west of UTC.
fn rule(s: &str) -> Option<Rule> {
    let (west, rest) = hms(name(s)?)?;
    let std = -west;
    if rest.is_empty() {
        return Some(Rule { std, dst: None });
    }
    let rest = name(rest)?;
    let (dst, rest) = match rest.as_bytes().first() {
        Some(b',') | None => (std + 3600, rest),
        Some(_) => {
            let (west, rest) = hms(rest)?;
            (-west, rest)
        }
    };
    let mut dates = rest.strip_prefix(',')?.split(',');
    let (start, end) = (date(dates.next()?)?, date(dates.next()?)?);
    Some(Rule {
        std,
        dst: Some((dst, start, end)),
    })
}

impl Rule {
    fn offset(&self, t: i64) -> i32 {
        let Some((dst, start, end)) = self.dst else {
            return self.std;
        };
        let year = year_of((t + i64::from(self.std)).div_euclid(86_400));
        // each turn is said in the local time before it
        let on = rule_day(year, start) * 86_400 + i64::from(start[3]) - i64::from(self.std);
        let off = rule_day(year, end) * 86_400 + i64::from(end[3]) - i64::from(dst);
        let summer = if on < off {
            (on..off).contains(&t)
        } else {
            !(off..on).contains(&t)
        };
        if summer { dst } else { self.std }
    }
}

impl Zone {
    /// A TZif file's zone; UTC when it isn't one.
    pub fn parse(d: &[u8]) -> Zone {
        Zone::read(d).unwrap_or_default()
    }

    fn read(d: &[u8]) -> Option<Zone> {
        // version 1 (a NUL), 2, 3 or 4; from 2 on, a second block with 64-bit times and a
        // footer follow the first
        let version = *d.get(4)?;
        if !matches!(version, 0 | b'2'..=b'4') {
            return None;
        }
        let first = Block::at(d, 0, 4)?;
        let b = if version == 0 {
            first
        } else {
            Block::at(d, first.end, 8)?
        };
        // within the file (`Block::at` checked it): no index below can overflow
        let kinds = b.at + b.times * b.wide;
        let offsets = kinds + b.times;
        let offset = |i: usize| (i < b.types).then(|| be32(d, offsets + 6 * i)).flatten();
        let mut transitions = Vec::with_capacity(b.times);
        for n in 0..b.times {
            let t = if b.wide == 8 {
                be64(d, b.at + 8 * n)?
            } else {
                i64::from(be32(d, b.at + 4 * n)?)
            };
            transitions.push((t, offset(usize::from(*d.get(kinds + n)?))?));
        }
        let rule = (version != 0)
            .then(|| d.get(b.end..))
            .flatten()
            .and_then(|f| std::str::from_utf8(f).ok())
            .and_then(|f| f.strip_prefix('\n')?.split('\n').next())
            .and_then(rule);
        Some(Zone {
            transitions,
            first: offset(0).unwrap_or(0),
            rule,
        })
    }

    /// The offset from UTC at `t` (seconds since 1970, UTC), in seconds.
    pub fn offset(&self, t: i64) -> i32 {
        match (self.transitions.last(), self.rule) {
            (Some((last, _)), Some(r)) if t >= *last => r.offset(t),
            (None, Some(r)) => r.offset(t),
            _ => self
                .transitions
                .iter()
                .rev()
                .find(|(at, _)| *at <= t)
                .map_or(self.first, |(_, o)| *o),
        }
    }

    /// The local day `t` (seconds since 1970, UTC) falls on.
    fn day(&self, t: i64) -> Day {
        Day(t
            .saturating_add(i64::from(self.offset(t)))
            .div_euclid(86_400))
    }

    /// The zone of a POSIX `TZ` string, for a test.
    #[cfg(test)]
    pub fn of_rule(tz: &str) -> Zone {
        Zone {
            rule: rule(tz),
            ..Zone::default()
        }
    }
}

/// The box's clock: the system's, in the zone it is set to (read again now and then); under
/// test, one given to the front end that doesn't move.
pub struct Clock {
    source: Source,
}

enum Source {
    System {
        zone: Arc<Zone>,
        read: Instant,
    },
    /// A test's: the front end's tests draw no time of day that moves.
    #[cfg(test)]
    Fixed(Option<u32>),
}

impl Clock {
    /// The system's clock and time zone.
    pub fn system() -> Clock {
        Clock {
            source: Source::System {
                zone: Arc::new(load(Path::new(ZONE_FILE))),
                read: Instant::now(),
            },
        }
    }

    /// A clock that always says `seconds` (none: no time of day known).
    #[cfg(test)]
    pub fn fixed(seconds: Option<u32>) -> Clock {
        Clock {
            source: Source::Fixed(seconds),
        }
    }

    /// The second of the local day now, and the day it is there; none before the system's
    /// clock is past 2001 (a box without a clock battery, before the network set it).
    pub fn now(&mut self) -> Option<(u32, Today)> {
        let (zone, read) = match &mut self.source {
            Source::System { zone, read } => (zone, read),
            // a test's day: the first of 1970, in UTC
            #[cfg(test)]
            Source::Fixed(s) => return s.map(|s| (s, Today::at(i64::from(s), Arc::default()))),
        };
        if read.elapsed() >= RELOAD {
            let z = load(Path::new(ZONE_FILE));
            if z != **zone {
                *zone = Arc::new(z);
            }
            *read = Instant::now();
        }
        let t = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()?;
        if t < 1_000_000_000 {
            return None;
        }
        let secs = u32::try_from((t + i64::from(zone.offset(t))).rem_euclid(86_400)).ok()?;
        Some((secs, Today::at(t, zone.clone())))
    }
}

/// The zone in the file at `path`: UTC when it can't be read, is larger than [`ZONE_MAX`]
/// (read no further than that), or isn't a zone file.
fn load(path: &Path) -> Zone {
    let mut d = Vec::new();
    let read = std::fs::File::open(path).and_then(|f| f.take(ZONE_MAX + 1).read_to_end(&mut d));
    match read {
        Ok(n) if u64::try_from(n).is_ok_and(|n| n <= ZONE_MAX) => Zone::parse(&d),
        Ok(_) | Err(_) => Zone::default(),
    }
}

/// `21:05` for a second of the day (24-hour), wrapping past midnight.
pub fn hh_mm(seconds: u32) -> String {
    let m = (seconds / 60) % 1440;
    format!("{:02}:{:02}", m / 60, m % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(y: i64, m: i64, d: i64, h: i64) -> i64 {
        days_from_civil(y, m, d) * 86_400 + h * 3600
    }

    #[test]
    fn a_rule_turns_on_its_sundays() {
        let r = rule("CET-1CEST,M3.5.0,M10.5.0/3").expect("a rule");
        assert_eq!(r.offset(at(2027, 1, 15, 12)), 3600);
        // 2027: the last Sundays are 28 March and 31 October; both turns at 01:00 UTC
        assert_eq!(r.offset(at(2027, 3, 28, 0)), 3600);
        assert_eq!(r.offset(at(2027, 3, 28, 1)), 7200);
        assert_eq!(r.offset(at(2027, 10, 31, 0)), 7200);
        assert_eq!(r.offset(at(2027, 10, 31, 1)), 3600);
        // a zone west of UTC, and one south of the equator
        let w = rule("EST5EDT,M3.2.0,M11.1.0").expect("a rule");
        assert_eq!(w.offset(at(2027, 7, 1, 12)), -4 * 3600);
        assert_eq!(w.offset(at(2027, 12, 1, 12)), -5 * 3600);
        let s = rule("AEST-10AEDT,M10.1.0,M4.1.0/3").expect("a rule");
        assert_eq!(s.offset(at(2027, 1, 1, 0)), 11 * 3600);
        assert_eq!(s.offset(at(2027, 7, 1, 0)), 10 * 3600);
        assert_eq!(rule("<+0530>-5:30").map(|r| r.offset(0)), Some(19_800));
        assert_eq!(rule("nonsense"), None);
    }

    #[test]
    fn a_tzif_file_gives_its_transitions_then_its_rule() {
        // version 2: an empty first block, then one transition (2000-01-01, to +1 h) between
        // two types, and a footer
        let mut d = Vec::new();
        header(&mut d, b'2', [0; 6]);
        header(&mut d, b'2', [0, 0, 0, 1, 2, 0]);
        d.extend(i64::to_be_bytes(at(2000, 1, 1, 0)));
        d.push(1);
        for off in [0i32, 3600] {
            d.extend(off.to_be_bytes());
            d.extend([0u8, 0]);
        }
        d.extend(b"\nCET-1CEST,M3.5.0,M10.5.0/3\n");
        let z = Zone::parse(&d);
        assert_eq!(z.offset(at(1999, 6, 1, 0)), 0);
        assert_eq!(z.offset(at(2027, 1, 1, 0)), 3600);
        assert_eq!(z.offset(at(2027, 7, 1, 0)), 7200);
        // not a zone file: UTC
        assert_eq!(Zone::parse(b"junk").offset(at(2027, 7, 1, 0)), 0);
        assert_eq!(Zone::parse(&d[..60]).offset(0), 0);
    }

    /// A TZif header: its version byte and its six counts (UT/local, standard/wall, leap
    /// seconds, transitions, types, abbreviation bytes).
    fn header(d: &mut Vec<u8>, version: u8, counts: [u32; 6]) {
        d.extend(b"TZif");
        d.push(version);
        d.extend([0u8; 15]);
        for c in counts {
            d.extend(c.to_be_bytes());
        }
    }

    /// A whole version 1 file: one transition (2000-01-01, to +1 h) between two types.
    fn v1() -> Vec<u8> {
        let mut d = Vec::new();
        header(&mut d, 0, [0, 0, 0, 1, 2, 4]);
        d.extend(
            i32::try_from(at(2000, 1, 1, 0))
                .expect("in range")
                .to_be_bytes(),
        );
        d.push(1);
        for off in [0i32, 3600] {
            d.extend(off.to_be_bytes());
            d.extend([0u8, 0]);
        }
        d.extend(b"UTC\0");
        d
    }

    #[test]
    fn a_version_1_file_is_read_without_a_footer() {
        let z = Zone::read(&v1()).expect("a zone");
        assert_eq!(z.offset(at(1999, 6, 1, 0)), 0);
        assert_eq!(z.offset(at(2027, 7, 1, 0)), 3600);
        assert_eq!(z.rule, None);
    }

    /// No count in a header is trusted: each that the file can't hold, every cut of it and a
    /// version that isn't one are UTC, and nothing is kept by a count before it is checked.
    #[test]
    fn a_hostile_header_is_utc() {
        let huge = [u32::MAX, 0x7fff_ffff, 0x4000_0000, 1 << 28];
        for n in huge {
            for slot in 0..6 {
                let mut counts = [0, 0, 0, 1, 2, 4];
                counts[slot] = n;
                let mut d = Vec::new();
                header(&mut d, 0, counts);
                // the rest of a plausible body, far shorter than the counts say
                d.extend(v1()[HEADER..].iter());
                assert_eq!(Zone::read(&d), None, "count {slot} at {n:#x}");
                // and a 44-byte file that only says so
                assert_eq!(Zone::read(&d[..HEADER]), None);
                // the same lie in a second block
                let mut d2 = v1();
                d2[4] = b'2';
                header(&mut d2, b'2', counts);
                d2.extend(b"\nUTC0\n");
                assert_eq!(Zone::read(&d2), None, "v2: count {slot} at {n:#x}");
            }
        }
        // every cut of a whole file
        let d = v1();
        for n in 0..d.len() {
            assert_eq!(Zone::read(&d[..n]), None, "cut at {n}");
        }
        // a version that isn't one
        for v in [b'1', b'5', b'x', 0xff] {
            let mut d = v1();
            d[4] = v;
            assert_eq!(Zone::read(&d), None, "version {v:#x}");
        }
        // a transition of a type the file doesn't have
        let mut d = v1();
        d[HEADER + 4] = 2;
        assert_eq!(Zone::read(&d), None);
        assert_eq!(Zone::parse(&d), Zone::default());
    }

    #[test]
    fn a_v2_file_whose_second_block_is_cut_is_utc() {
        let mut whole = v1();
        whole[4] = b'2';
        let first = whole.len();
        header(&mut whole, b'2', [0, 0, 0, 1, 2, 4]);
        whole.extend(at(2000, 1, 1, 0).to_be_bytes());
        whole.push(1);
        for off in [0i32, 3600] {
            whole.extend(off.to_be_bytes());
            whole.extend([0u8, 0]);
        }
        whole.extend(b"UTC\0");
        let body = whole.len();
        whole.extend(b"\n<+01>-1\n");
        let z = Zone::read(&whole).expect("a zone");
        assert_eq!(z.offset(at(2027, 7, 1, 0)), 3600);
        assert!(z.rule.is_some());
        // the second header missing, cut within, or its data cut: none
        for n in first..body {
            assert_eq!(Zone::read(&whole[..n]), None, "cut at {n}");
        }
        // the second header not one
        let mut d = whole.clone();
        d[first] = b'X';
        assert_eq!(Zone::read(&d), None);
        // the footer cut: the transitions still hold, with no rule past them
        let z = Zone::read(&whole[..body + 3]).expect("a zone");
        assert_eq!(z.offset(at(2027, 7, 1, 0)), 3600);
    }

    #[test]
    fn a_zone_file_is_read_up_to_its_limit() {
        let dir = std::env::temp_dir().join(format!("tern-clock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let small = dir.join("small");
        std::fs::write(&small, v1()).expect("written");
        assert_eq!(load(&small).offset(at(2027, 7, 1, 0)), 3600);
        // a zone file with more after it than any zone has: not read, UTC
        let mut big = v1();
        big.resize(usize::try_from(ZONE_MAX).expect("fits") + 1, 0);
        let large = dir.join("large");
        std::fs::write(&large, &big).expect("written");
        assert_eq!(load(&large), Zone::default());
        // none there
        assert_eq!(load(&dir.join("none")), Zone::default());
        std::fs::remove_dir_all(&dir).expect("removed");
    }

    #[test]
    fn a_fixed_clock_says_its_time() {
        assert_eq!(Clock::fixed(None).now(), None);
        assert_eq!(Clock::fixed(Some(3600)).now().map(|n| n.0), Some(3600));
    }

    #[test]
    fn a_day_is_told_by_its_date_and_by_a_moment_in_the_box_s_zone() {
        let date = |year, month, day| Date { year, month, day };
        for d in [
            date(1970, 1, 1),
            date(2024, 2, 29),
            date(2026, 12, 31),
            date(2027, 3, 1),
        ] {
            assert_eq!(Day::of(d).date(), d);
        }
        // Tuesday 29 December 2026
        assert_eq!(Day::of(date(2026, 12, 29)).weekday(), 2);
        // the same moment, 23:30 UTC: the next day east of it, the same one west
        let t = at(2026, 12, 29, 23) + 1800;
        let day = |tz| Today::at(t, Arc::new(Zone::of_rule(tz))).day.date();
        assert_eq!(day("UTC0"), date(2026, 12, 29));
        assert_eq!(day("CET-1CEST,M3.5.0,M10.5.0/3"), date(2026, 12, 30));
        assert_eq!(day("EST5EDT,M3.2.0,M11.1.0"), date(2026, 12, 29));
        // a moment's day is told by its own offset, not today's: 22:30 UTC in July is past
        // midnight in summer time only
        let winter = Today::at(t, Arc::new(Zone::of_rule("CET-1CEST,M3.5.0,M10.5.0/3")));
        let july = u64::try_from(at(2027, 7, 1, 22) + 1800).expect("after 1970");
        assert_eq!(winter.day_of(july).date(), date(2027, 7, 2));
        let january = u64::try_from(at(2027, 1, 1, 22) + 1800).expect("after 1970");
        assert_eq!(winter.day_of(january).date(), date(2027, 1, 1));
    }

    #[test]
    fn the_time_reads_in_24_hours() {
        assert_eq!(hh_mm(0), "00:00");
        assert_eq!(hh_mm(21 * 3600 + 5 * 60 + 59), "21:05");
        assert_eq!(hh_mm(86_400 + 60), "00:01");
    }
}
