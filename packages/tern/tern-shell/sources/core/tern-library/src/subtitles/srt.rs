// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! SubRip, read tolerantly and written plainly: a file from the internet in, one the player's
//! reader takes without surprises out.
//!
//! **Read** ([`parse`]): a cue is a line of two times and the lines after it up to a blank one;
//! the number before it doesn't matter. Times take a comma or a point and one to three digits
//! after it, or none. A cue without text, or that ends before it starts, is left out; the rest
//! are put in the order of their times. At most [`MAX_BYTES`], [`MAX_CUES`] and, in a cue,
//! [`MAX_TEXT`]; anything that has no cue at all (a web page, another format) is none.
//!
//! **Written** ([`write`]): numbered from 1, `\n` line ends, UTF-8, no control character.

use std::fmt::Write as _;

/// The largest file read: a long film's full subtitle is about 200 KB.
pub const MAX_BYTES: usize = 2 * 1024 * 1024;
/// The most cues taken: past it a file is no subtitle.
pub const MAX_CUES: usize = 20_000;
/// The most characters of one cue.
const MAX_TEXT: usize = 2_000;
/// The latest time taken: a day.
const MAX_MILLIS: i64 = 24 * 3600 * 1000;

/// One cue, in milliseconds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cue {
    pub start: i64,
    pub end: i64,
    /// Its lines, their markup as it came.
    pub text: String,
}

/// The cues of `text`; none when it holds no SubRip, or more than the limits.
pub fn parse(text: &str) -> Option<Vec<Cue>> {
    if text.len() > MAX_BYTES {
        return None;
    }
    let mut cues: Vec<Cue> = Vec::new();
    let mut now: Option<Cue> = None;
    let mut size = 0;
    for line in text.split(['\n', '\r']).map(clean) {
        // `\r\n` splits into a line and an empty one: a blank line is one without text
        if let Some((start, end)) = times(&line) {
            keep(&mut cues, now.take(), true)?;
            now = Some(Cue {
                start,
                end,
                text: String::new(),
            });
            size = 0;
            continue;
        }
        let Some(cue) = &mut now else { continue };
        let line = line.trim_end();
        if line.trim().is_empty() {
            continue;
        }
        let room = MAX_TEXT.saturating_sub(size);
        if room == 0 {
            continue;
        }
        if !cue.text.is_empty() {
            cue.text.push('\n');
        }
        size += line.chars().take(room).count();
        cue.text.extend(line.chars().take(room));
    }
    keep(&mut cues, now, false)?;
    cues.sort_by_key(|c| (c.start, c.end));
    (!cues.is_empty()).then_some(cues)
}

/// The cue read; `another` follows, whose number is this one's last line then. None past
/// [`MAX_CUES`].
fn keep(cues: &mut Vec<Cue>, cue: Option<Cue>, another: bool) -> Option<()> {
    let Some(mut c) = cue else { return Some(()) };
    let number = |l: &str| !l.is_empty() && l.trim().bytes().all(|b| b.is_ascii_digit());
    match c.text.rsplit_once('\n') {
        _ if !another => {}
        Some((before, last)) if number(last) => c.text = before.to_string(),
        None if number(&c.text) => c.text.clear(),
        Some(_) | None => {}
    }
    if !c.text.is_empty() && c.end > c.start {
        if cues.len() >= MAX_CUES {
            return None;
        }
        cues.push(c);
    }
    Some(())
}

/// A line without its control characters (a tab is a space) and marks of order that change what
/// is around them.
fn clean(line: &str) -> String {
    line.chars()
        .filter_map(|c| match c {
            '\t' => Some(' '),
            '\u{feff}' => None,
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// `00:01:02,345 --> 00:01:04,000`, and whatever follows (positions).
fn times(line: &str) -> Option<(i64, i64)> {
    let (a, b) = line.split_once("-->")?;
    let b = b.split_whitespace().next()?;
    Some((time(a.trim())?, time(b)?))
}

fn time(t: &str) -> Option<i64> {
    let (clock, fraction) = match t.split_once([',', '.']) {
        Some((c, f)) => (c, f),
        None => (t, ""),
    };
    let digits = |s: &str, max: usize| -> Option<i64> {
        let s = s.trim();
        (!s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse().ok())?
    };
    let mut seconds = 0;
    let mut parts = 0;
    for p in clock.split(':') {
        // (before the sum: three parts of three digits are all it has to hold)
        if parts == 3 {
            return None;
        }
        seconds = seconds * 60 + digits(p, 3)?;
        parts += 1;
    }
    if parts < 2 {
        return None;
    }
    let millis = if fraction.is_empty() {
        0
    } else {
        let n = digits(fraction, 3)?;
        n * [100, 10, 1][fraction.trim().len() - 1]
    };
    let t = seconds * 1000 + millis;
    (t <= MAX_MILLIS).then_some(t)
}

/// The cues as a file's text.
pub fn write(cues: &[Cue]) -> String {
    let mut out = String::new();
    let clock = |t: i64| {
        let t = t.max(0);
        format!(
            "{:02}:{:02}:{:02},{:03}",
            t / 3_600_000,
            t / 60_000 % 60,
            t / 1000 % 60,
            t % 1000
        )
    };
    for (i, c) in cues.iter().enumerate() {
        // a String takes every write
        let _ = write!(
            out,
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            clock(c.start),
            clock(c.end),
            c.text
        );
    }
    out
}

/// Whether a cue is an advertisement (they come first or last in a file, and are not timed to
/// the film): it holds a web address or the provider's name.
pub fn is_advert(c: &Cue) -> bool {
    let t = c.text.to_lowercase();
    [
        "www.",
        "http:",
        "https:",
        "opensubtitles",
        ".com",
        ".org",
        ".net",
    ]
    .iter()
    .any(|w| t.contains(w))
}

/// `cues` without the advertisements among the first and the last [`EDGE`].
pub fn without_adverts(cues: &[Cue]) -> Vec<&Cue> {
    let n = cues.len();
    cues.iter()
        .enumerate()
        .filter(|(i, c)| !((*i < EDGE || *i + EDGE >= n) && is_advert(c)))
        .map(|(_, c)| c)
        .collect()
}

/// How many cues at either end may be advertisements.
const EDGE: usize = 4;

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(start: i64, end: i64, text: &str) -> Cue {
        Cue {
            start,
            end,
            text: text.into(),
        }
    }

    #[test]
    fn a_plain_file_and_back() {
        let file = "1\n00:00:01,000 --> 00:00:02,500\nHello.\n\n\
                    2\n01:02:03,004 --> 01:02:05,000\n<i>Two</i>\nlines\n\n";
        let cues = parse(file).expect("cues");
        assert_eq!(
            cues,
            [
                cue(1_000, 2_500, "Hello."),
                cue(3_723_004, 3_725_000, "<i>Two</i>\nlines"),
            ]
        );
        assert_eq!(write(&cues), file);
    }

    #[test]
    fn files_as_people_make_them() {
        // a mark, `\r\n`, no numbers, a point, short fractions, positions, no blank line
        // between, out of order, an empty cue, one that ends before it starts, a tab, control
        // characters, no line end at the end
        let file = "\u{feff}\r\n\r\n7\r\n00:00:10.5 --> 00:00:11,25 X1:0 X2:1\r\nten\tand\u{7}\r\n\
                    \r\n00:05 --> 00:06\r\nfive\r\n8\r\n0:00:07,000-->0:00:08,000\r\nseven\r\n\r\n\
                    9\r\n00:00:20,000 --> 00:00:21,000\r\n\r\n\
                    10\r\n00:00:31,000 --> 00:00:30,000\r\nback\r\n\r\n\
                    11\r\n00:00:40,000 --> 00:00:41,000\r\nlast";
        assert_eq!(
            parse(file).expect("cues"),
            [
                cue(5_000, 6_000, "five"),
                cue(7_000, 8_000, "seven"),
                cue(10_500, 11_250, "ten and"),
                cue(40_000, 41_000, "last"),
            ]
        );
        // old line ends alone
        assert_eq!(
            parse("1\r00:00:01,000 --> 00:00:02,000\rHi\r\r").expect("cues"),
            [cue(1_000, 2_000, "Hi")]
        );
        // a blank line inside a cue doesn't lose what follows
        assert_eq!(
            parse("00:00:01,000 --> 00:00:02,000\na\n\nb").expect("cues"),
            [cue(1_000, 2_000, "a\nb")]
        );
    }

    #[test]
    fn what_is_no_subrip() {
        for no in [
            "",
            "<html><body>Too many requests</body></html>",
            "{\"message\":\"no\"}",
            "{0}{25}Hello",
            "00:00:01,000 --> 00:00:02,000\n",
            "1\n99999:00:00,000 --> 99999:00:01,000\nx",
            "1\n48:00:00,000 --> 48:00:01,000\nx",
            "1\na:b:c --> d:e:f\nx",
            "1\n00:00:01,0000 --> 00:00:02,0000\nx",
            "1\n1 --> 2\nx",
            "--> -->\n-->",
            "00:00:0é,000 --> 00:00:02,000\nx",
        ] {
            assert_eq!(parse(no), None, "{no}");
        }
    }

    #[test]
    fn a_time_of_any_number_of_parts_is_read_or_refused() {
        for n in [1, 4, 5, 10, 11, 50, 100_000] {
            let t = vec!["999"; n].join(":");
            assert_eq!(time(&t), None, "{n} parts");
            assert_eq!(parse(&format!("{t} --> {t}\nx")), None, "{n} parts");
        }
        assert_eq!(time("0:0:0:1"), None);
        assert_eq!(time("23:59:59,999"), Some(MAX_MILLIS - 1));
        assert_eq!(time("999:999:999,999"), None, "past a day");
    }

    #[test]
    fn the_limits() {
        assert_eq!(parse(&"a".repeat(MAX_BYTES + 1)), None);
        let long = format!("00:00:01,000 --> 00:00:02,000\n{}\nmore", "é".repeat(5_000));
        assert_eq!(parse(&long).expect("cut")[0].text.chars().count(), MAX_TEXT);
        let one = "00:00:01,000 --> 00:00:02,000\nx\n\n";
        assert_eq!(
            parse(&one.repeat(MAX_CUES)).map(|c| c.len()),
            Some(MAX_CUES)
        );
        assert_eq!(parse(&one.repeat(MAX_CUES + 1)), None);
    }

    #[test]
    fn what_is_written_is_read_again_the_same() {
        let cues = vec![
            cue(0, 1, "a --> b"),
            cue(3, 4, "7"),
            cue(5, 86_399_999, "x\n1984"),
        ];
        assert_eq!(parse(&write(&cues)).expect("cues"), cues);
        // a time before the start is the start
        assert!(write(&[cue(-5, 10, "x")]).contains("00:00:00,000 --> 00:00:00,010"));
    }

    #[test]
    fn advertisements_at_the_ends_only() {
        let mut cues: Vec<Cue> = (0..20)
            .map(|i| cue(i * 1000, i * 1000 + 500, "line"))
            .collect();
        cues[0].text = "Advertise here: www.example.org".into();
        cues[10].text = "Visit www.example.org, she said".into();
        cues[19].text = "Support us at OpenSubtitles".into();
        let left = without_adverts(&cues);
        assert_eq!(left.len(), 18);
        assert_eq!((left[0].start, left[17].start), (1_000, 18_000));
    }
}
