// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! FFmpeg's log lines, rate-limited before they reach the journal.
//!
//! On the Pi the journal lived in 2 MB of RAM; one FFmpeg warning repeated 200 times a second
//! (the `spdif` muxer's, during TrueHD passthrough) turned it over in 20 s and took the whole
//! boot's log with it. So each kind of line (its text with the numbers masked: the same
//! warning about another timestamp is the same kind) is shown at most [`PER_KIND`] times per
//! [`WINDOW`], and all of FFmpeg at most [`TOTAL`] lines; the rest are counted, and one line
//! per kind says how many there were once its window is over (when the next line of any kind
//! comes, or at [`LogLimiter::flush`]). The caps hold at FFmpeg's default level, `warning`,
//! and quieter ones; a more verbose `TERN_FFMPEG_LOG` (`info`, `verbose`, `debug`) is set to
//! diagnose a file, so then every line shows ([`caps_apply`]). Pure: the caller passes the
//! time, so it is tested without FFmpeg; `ff` feeds it from FFmpeg's log callback.

use std::collections::HashMap;
use std::time::Duration;

/// How long a kind's count runs.
pub const WINDOW: Duration = Duration::from_secs(60);
/// Lines of one kind shown per window.
pub const PER_KIND: u32 = 3;
/// Lines shown per window in all.
pub const TOTAL: u32 = 50;
/// Kinds counted at once; lines of further kinds are counted together.
pub const MAX_KINDS: usize = 128;

struct Kind {
    since: Duration,
    shown: u32,
    suppressed: u64,
    /// The last line not shown, for the summary.
    last: String,
}

/// The limiter's state: one per process (`ff`), or per test.
pub struct LogLimiter {
    /// Whether the caps hold ([`caps_apply`]); without them every line shows.
    capped: bool,
    kinds: HashMap<String, Kind>,
    total_since: Duration,
    total_shown: u32,
    /// Lines of kinds beyond [`MAX_KINDS`], not shown.
    overflow: u64,
}

impl Default for LogLimiter {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether the caps hold at `TERN_FFMPEG_LOG=level` (a name `tern_core::settings` checked):
/// at `warning`, the default, and the quieter `error` and `quiet`; not at `info`, `verbose`
/// and `debug`, which are asked for to see everything FFmpeg says about a file. An unknown
/// name counts as `warning`, as `ff::init` sets it.
pub fn caps_apply(level: &str) -> bool {
    !matches!(level, "info" | "verbose" | "debug")
}

/// The line with each run of digits (and a `0x` hex number) as `#`: what makes two lines one
/// kind.
pub fn kind_of(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() {
            let hex = b[i] == b'0' && b.get(i + 1).is_some_and(|&c| c == b'x' || c == b'X');
            i += if hex { 2 } else { 1 };
            while i < b.len() && (b[i].is_ascii_digit() || (hex && b[i].is_ascii_hexdigit())) {
                i += 1;
            }
            out.push('#');
        } else {
            let start = i;
            while i < b.len() && !b[i].is_ascii_digit() {
                i += 1;
            }
            // the cuts are at ASCII digits, so on character boundaries
            out.push_str(&line[start..i]);
        }
    }
    out
}

/// One line for a kind's lines not shown in its window; `shown`: how many of the kind were.
fn summary(n: u64, shown: u32, line: &str) -> String {
    let secs = WINDOW.as_secs();
    if shown > 0 {
        format!("{n} more like this in {secs} s, not shown: {line}")
    } else {
        // held back by the cap on all lines alone
        format!("{n} lines like this in {secs} s, not shown ({TOTAL} lines shown in all): {line}")
    }
}

impl LogLimiter {
    /// A limiter with the caps on.
    pub fn new() -> Self {
        LogLimiter {
            capped: true,
            kinds: HashMap::new(),
            total_since: Duration::ZERO,
            total_shown: 0,
            overflow: 0,
        }
    }

    /// Turns the caps on or off ([`caps_apply`]); the counts so far are printed first.
    pub fn set_capped(&mut self, now: Duration, capped: bool) -> Vec<String> {
        if capped == self.capped {
            return Vec::new();
        }
        self.capped = capped;
        self.flush(now)
    }

    /// The lines to print for one of FFmpeg's (without its newline) at `now`: none, the line,
    /// and before it the summaries of windows that are over.
    pub fn line(&mut self, now: Duration, line: &str) -> Vec<String> {
        let mut out = self.expire(now, false);
        if !self.capped {
            out.push(line.to_string());
            return out;
        }
        if now >= self.total_since + WINDOW {
            self.total_since = now;
            self.total_shown = 0;
        }
        let key = kind_of(line);
        if !self.kinds.contains_key(&key) && self.kinds.len() >= MAX_KINDS {
            self.overflow += 1;
            return out;
        }
        let kind = self.kinds.entry(key).or_insert(Kind {
            since: now,
            shown: 0,
            suppressed: 0,
            last: String::new(),
        });
        if kind.shown < PER_KIND && self.total_shown < TOTAL {
            kind.shown += 1;
            self.total_shown += 1;
            out.push(line.to_string());
            if kind.shown == PER_KIND {
                out.push(format!(
                    "(more lines like the one above are counted, not shown, for {} s)",
                    WINDOW.as_secs()
                ));
            }
        } else {
            kind.suppressed += 1;
            kind.last = line.to_string();
        }
        out
    }

    /// The summaries of every window with lines not shown, whether over or not (at the end of
    /// a file), and the counts reset.
    pub fn flush(&mut self, now: Duration) -> Vec<String> {
        self.expire(now, true)
    }

    fn expire(&mut self, now: Duration, all: bool) -> Vec<String> {
        let mut out = Vec::new();
        let mut done: Vec<(Duration, String)> = Vec::new();
        for (key, k) in &self.kinds {
            if all || now >= k.since + WINDOW {
                done.push((k.since, key.clone()));
            }
        }
        // oldest first, so the journal reads in order
        done.sort();
        for (_, key) in done {
            if let Some(k) = self.kinds.remove(&key)
                && k.suppressed > 0
            {
                out.push(summary(k.suppressed, k.shown, &k.last));
            }
        }
        if self.overflow > 0 && (all || now >= self.total_since + WINDOW) {
            out.push(format!(
                "{} more lines of other kinds in {} s, not shown",
                self.overflow,
                WINDOW.as_secs()
            ));
            self.overflow = 0;
        }
        out
    }
}

/// Joins the parts FFmpeg logs one line in (a part without a newline continues), per thread.
#[derive(Default)]
pub struct LineJoiner {
    pending: String,
}

impl LineJoiner {
    /// The finished line, without its newline, once a part ends one.
    pub fn part(&mut self, part: &str) -> Option<String> {
        self.pending.push_str(part);
        if !self.pending.ends_with('\n') {
            // a runaway part without a newline is cut, not kept growing
            if self.pending.len() > 4096 {
                return Some(std::mem::take(&mut self.pending));
            }
            return None;
        }
        let line = std::mem::take(&mut self.pending);
        Some(line.trim_end_matches(['\n', '\r']).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    const DTS: &str = "[spdif @ 0x55d0c0a0f0] Application provided invalid, non monotonically \
                       increasing dts to muxer in stream 0: 836642 >= 836642";

    fn dts(n: u64) -> String {
        DTS.replace("836642", &n.to_string())
    }

    #[test]
    fn numbers_and_addresses_dont_make_a_new_kind() {
        assert_eq!(kind_of(&dts(1)), kind_of(&dts(98765)));
        assert_eq!(
            kind_of("[spdif @ 0xdeadbeef] stream 0: 12 >= 12"),
            "[spdif @ #] stream #: # >= #"
        );
        assert_ne!(kind_of("Unusual frame timing"), kind_of(&dts(1)));
        assert_eq!(kind_of("ü 12 ä"), "ü # ä");
    }

    #[test]
    fn a_flood_shows_a_few_lines_then_one_count_per_window() {
        let mut l = LogLimiter::new();
        let mut printed = Vec::new();
        // 200 lines a second for 150 s, as the spdif muxer did on the Pi
        for i in 0..150 * 200u64 {
            let now = Duration::from_millis(i * 5);
            printed.extend(l.line(now, &dts(i)));
        }
        printed.extend(l.flush(s(150)));
        // three lines and a note in each of the three windows, and a count after each
        let shown = printed.iter().filter(|p| p.starts_with("[spdif")).count();
        assert_eq!(shown, 9, "{printed:#?}");
        let counts: Vec<&String> = printed
            .iter()
            .filter(|p| p.contains("more like this"))
            .collect();
        assert_eq!(counts.len(), 3, "{printed:#?}");
        assert!(
            counts[0].starts_with("11997 more like this in 60 s"),
            "{}",
            counts[0]
        );
        assert!(printed.len() <= 15, "{}", printed.len());
    }

    #[test]
    fn other_kinds_are_not_held_back_by_a_flood() {
        let mut l = LogLimiter::new();
        for i in 0..1000 {
            l.line(Duration::from_millis(i), &dts(i));
        }
        let out = l.line(s(2), "[spdif @ 0x1] Unusual frame timing: 8672 => 10456");
        assert_eq!(out, ["[spdif @ 0x1] Unusual frame timing: 8672 => 10456"]);
    }

    #[test]
    fn all_lines_together_are_capped_too() {
        let mut l = LogLimiter::new();
        let mut shown = 0;
        for i in 0..200 {
            // a different kind each time (letters, not numbers)
            let line = format!("error {}", "x".repeat(i + 1));
            shown += l
                .line(s(1), &line)
                .iter()
                .filter(|p| p.starts_with("error"))
                .count();
        }
        assert_eq!(shown, TOTAL as usize);
        let out = l.flush(s(2));
        assert!(out.iter().any(|p| p.contains("other kinds")), "{out:?}");
        // a new window shows lines again
        assert_eq!(l.line(s(70), "error y").len(), 1);
    }

    #[test]
    fn lines_held_back_by_the_total_alone_say_so() {
        let mut l = LogLimiter::new();
        for i in 0..TOTAL {
            l.line(s(1), &format!("filler {}", "x".repeat(i as usize + 1)));
        }
        assert!(l.line(s(2), "late kind").is_empty());
        assert!(l.line(s(3), "late kind").is_empty());
        let out = l.flush(s(4));
        let late: Vec<_> = out.iter().filter(|p| p.ends_with("late kind")).collect();
        assert_eq!(
            late,
            ["2 lines like this in 60 s, not shown (50 lines shown in all): late kind"],
            "{out:#?}"
        );
    }

    #[test]
    fn verbose_levels_show_every_line() {
        assert!(caps_apply("warning") && caps_apply("error") && caps_apply("quiet"));
        assert!(caps_apply("unknown"), "ff::init sets warning for it");
        for level in ["info", "verbose", "debug"] {
            assert!(!caps_apply(level), "{level}");
        }
        let mut l = LogLimiter::new();
        // a flood under the caps, then the caps off (TERN_FFMPEG_LOG=debug): its count first
        for i in 0..10 {
            l.line(s(0), &dts(i));
        }
        let off = l.set_capped(s(1), false);
        assert_eq!(off.len(), 1, "{off:?}");
        assert!(off[0].starts_with("7 more like this"), "{off:?}");
        let mut shown = 0;
        for i in 0..2000u64 {
            // a flood of one kind and 300 kinds of their own
            let line = if i % 2 == 0 {
                dts(i)
            } else {
                format!("kind {}", "y".repeat((i % 600) as usize))
            };
            let out = l.line(Duration::from_millis(1000 + i), &line);
            assert_eq!(out, [line]);
            shown += out.len();
        }
        assert_eq!(shown, 2000);
        assert!(l.flush(s(10)).is_empty());
        // and on again
        assert!(l.set_capped(s(11), true).is_empty());
        let on: usize = (0..10).map(|i| l.line(s(12), &dts(i)).len()).sum();
        assert_eq!(on, PER_KIND as usize + 1, "three lines and the note");
    }

    #[test]
    fn nothing_suppressed_means_no_summary() {
        let mut l = LogLimiter::new();
        assert_eq!(l.line(s(0), "once").len(), 1);
        assert!(l.line(s(61), "other").len() == 1);
        assert!(l.flush(s(200)).is_empty());
    }

    #[test]
    fn parts_are_joined_into_lines() {
        let mut j = LineJoiner::default();
        assert_eq!(j.part("[h264 @ 0x1] first "), None);
        assert_eq!(
            j.part("second\n").as_deref(),
            Some("[h264 @ 0x1] first second")
        );
        assert_eq!(j.part("whole\r\n").as_deref(), Some("whole"));
        let long = "y".repeat(5000);
        assert_eq!(j.part(&long).map(|l| l.len()), Some(5000));
    }
}
