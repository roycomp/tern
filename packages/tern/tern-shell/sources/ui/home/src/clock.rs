// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The time of day where the box is, for Home's clock and the player's "ends at": the
//! system's clock and the time zone the system is set to (`/etc/localtime`, a TZif file,
//! RFC 8536: its transitions, and past the last of them its footer's rule, `M` dates only).
//! A file that can't be read, or isn't one, is UTC. The zone is read again every few
//! seconds, so a change of it (tern-timezone's, once the network is up) shows by itself.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const ZONE_FILE: &str = "/etc/localtime";
const RELOAD: Duration = Duration::from_secs(20);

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
    Some(i32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

fn be64(d: &[u8], at: usize) -> Option<i64> {
    Some(i64::from_be_bytes(d.get(at..at + 8)?.try_into().ok()?))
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

/// The year of a day counted from 1970-01-01.
fn year_of(days: i64) -> i64 {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    yoe + era * 400 + i64::from(mp >= 10)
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
        if d.get(..4)? != b"TZif" {
            return None;
        }
        let counts = |at: usize| -> Option<[usize; 6]> {
            let mut c = [0usize; 6];
            for (n, v) in c.iter_mut().enumerate() {
                *v = usize::try_from(be32(d, at + 20 + 4 * n)?).ok()?;
            }
            Some(c)
        };
        // the counts: UT/local indicators, standard/wall indicators, leap seconds,
        // transitions, types, abbreviation bytes
        let [isut, isstd, leap, times, types, chars] = counts(0)?;
        let v1 = times * 5 + types * 6 + chars + leap * 8 + isstd + isut;
        let (at, wide, [isut, isstd, leap, times, types, chars]) = if *d.get(4)? >= b'2' {
            let h = 44 + v1;
            if d.get(h..h + 4)? != b"TZif" {
                return None;
            }
            (h + 44, 8, counts(h)?)
        } else {
            (44, 4, [isut, isstd, leap, times, types, chars])
        };
        let kinds = at + times * wide;
        let offsets = kinds + times;
        let offset = |i: usize| (i < types).then(|| be32(d, offsets + 6 * i)).flatten();
        let mut transitions = Vec::with_capacity(times);
        for n in 0..times {
            let t = if wide == 8 {
                be64(d, at + 8 * n)?
            } else {
                i64::from(be32(d, at + 4 * n)?)
            };
            transitions.push((t, offset(usize::from(*d.get(kinds + n)?))?));
        }
        let end = offsets + types * 6 + chars + leap * (wide + 4) + isstd + isut;
        let rule = (wide == 8)
            .then(|| d.get(end..))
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
}

/// The box's clock: the zone it is set to, read again now and then.
pub struct Clock {
    zone: Zone,
    read: Instant,
}

impl Clock {
    pub fn new() -> Clock {
        Clock {
            zone: load(),
            read: Instant::now(),
        }
    }

    /// The second of the local day now; none before the system's clock is past 2001 (a box
    /// without a clock battery, before the network set it).
    pub fn seconds_of_day(&mut self) -> Option<u32> {
        if cfg!(test) {
            return None;
        }
        if self.read.elapsed() >= RELOAD {
            self.zone = load();
            self.read = Instant::now();
        }
        let t = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()?;
        if t < 1_000_000_000 {
            return None;
        }
        u32::try_from((t + i64::from(self.zone.offset(t))).rem_euclid(86_400)).ok()
    }
}

fn load() -> Zone {
    std::fs::read(ZONE_FILE).map_or_else(|_| Zone::default(), |d| Zone::parse(&d))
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
        let header = |d: &mut Vec<u8>, times: u32, types: u32| {
            d.extend(b"TZif2");
            d.extend([0u8; 15]);
            for c in [0, 0, 0, times, types, 0] {
                d.extend(u32::to_be_bytes(c));
            }
        };
        header(&mut d, 0, 0);
        header(&mut d, 1, 2);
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

    #[test]
    fn the_time_reads_in_24_hours() {
        assert_eq!(hh_mm(0), "00:00");
        assert_eq!(hh_mm(21 * 3600 + 5 * 60 + 59), "21:05");
        assert_eq!(hh_mm(86_400 + 60), "00:01");
    }
}
