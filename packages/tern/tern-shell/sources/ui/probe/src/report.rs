// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The result lines: one line each, starting `gpu-probe: `, saying in words what was
//! measured, so the journal reads without the program's source; and the statistics over a
//! phase's frames (average, 99th percentile, extremes). No line names a file or a folder:
//! a file is told by its index among those found and by its stream's facts.

use std::io::Write;

pub const PREFIX: &str = "gpu-probe:";
/// The longest line written (a GL info log can be long); cut at a char boundary.
const MAX_LINE: usize = 900;

/// `body` as one result line: the prefix, control characters as spaces, runs of spaces as
/// one, cut at [`MAX_LINE`].
pub fn line(body: &str) -> String {
    let mut out = String::with_capacity(PREFIX.len() + 1 + body.len().min(MAX_LINE));
    out.push_str(PREFIX);
    out.push(' ');
    let mut space = false;
    for c in body.trim().chars() {
        let c = if c.is_control() { ' ' } else { c };
        if c == ' ' {
            if space {
                continue;
            }
            space = true;
        } else {
            space = false;
        }
        if out.len() + c.len_utf8() > MAX_LINE {
            out.push_str(" [cut]");
            break;
        }
        out.push(c);
    }
    out
}

pub fn failed(step: &str, reason: &str) -> String {
    line(&format!("FAILED {step}: {reason}"))
}

pub fn skipped(step: &str, reason: &str) -> String {
    line(&format!("SKIPPED {step}: {reason}"))
}

/// Writes lines to stderr (the journal, as the core's own `tern-shell:` lines); a closed
/// stderr is ignored, never a panic.
pub fn emit(lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    if cfg!(test) {
        // the tests' output, captured by the harness's own macro
        for l in lines {
            eprintln!("{l}");
        }
        return;
    }
    let mut err = std::io::stderr().lock();
    for l in lines {
        let _ = writeln!(err, "{l}");
    }
    let _ = err.flush();
}

/// Values in milliseconds.
#[derive(Clone, Debug, Default)]
pub struct Samples(Vec<f64>);

impl Samples {
    pub fn push(&mut self, ms: f64) {
        if ms.is_finite() {
            self.0.push(ms);
        }
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn avg(&self) -> Option<f64> {
        (!self.0.is_empty()).then(|| self.0.iter().sum::<f64>() / self.0.len() as f64)
    }

    /// The nearest-rank percentile `p` (0-100]: the smallest value with at least p% of the
    /// values at or below it.
    pub fn percentile(&self, p: f64) -> Option<f64> {
        if self.0.is_empty() {
            return None;
        }
        let mut v = self.0.clone();
        v.sort_by(f64::total_cmp);
        let rank = ((p / 100.0) * v.len() as f64).ceil() as usize;
        v.get(rank.clamp(1, v.len()) - 1).copied()
    }

    pub fn max(&self) -> Option<f64> {
        self.0.iter().copied().max_by(f64::total_cmp)
    }

    /// `avg A / p99 B / max C ms (n N)`, or `none`.
    pub fn text(&self) -> String {
        match (self.avg(), self.percentile(99.0), self.max()) {
            (Some(a), Some(p), Some(m)) => {
                format!("avg {a:.2} / p99 {p:.2} / max {m:.2} ms (n {})", self.len())
            }
            (None, _, _) | (_, None, _) | (_, _, None) => "none".to_string(),
        }
    }
}

/// A DRM fourcc as its four characters (`P030`, `AR24`), or its number when they aren't
/// printable.
pub fn fourcc_text(fourcc: u32) -> String {
    let b = fourcc.to_le_bytes();
    if b.iter().all(|c| c.is_ascii_graphic()) {
        b.iter().map(|&c| char::from(c)).collect()
    } else {
        format!("{fourcc:#010x}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_one_line_with_the_prefix() {
        assert_eq!(line("  a\nb   c "), "gpu-probe: a b c");
        assert_eq!(
            failed("tap", "no picture"),
            "gpu-probe: FAILED tap: no picture"
        );
        assert_eq!(
            skipped("seek", "no file"),
            "gpu-probe: SKIPPED seek: no file"
        );
        let long = line(&"x".repeat(2000));
        assert!(long.len() <= MAX_LINE + " [cut]".len());
        assert!(long.ends_with(" [cut]"));
    }

    #[test]
    fn samples_say_their_spread() {
        let mut s = Samples::default();
        assert_eq!(s.text(), "none");
        for v in 1..=100 {
            s.push(f64::from(v));
        }
        s.push(f64::NAN);
        assert_eq!(s.len(), 100);
        assert_eq!(s.avg(), Some(50.5));
        assert_eq!(s.percentile(99.0), Some(99.0));
        assert_eq!(s.max(), Some(100.0));
        assert_eq!(s.text(), "avg 50.50 / p99 99.00 / max 100.00 ms (n 100)");
    }

    #[test]
    fn fourccs_read_as_drm_names_them() {
        assert_eq!(fourcc_text(u32::from_le_bytes(*b"P030")), "P030");
        assert_eq!(fourcc_text(u32::from_le_bytes(*b"AR24")), "AR24");
        assert_eq!(fourcc_text(1), "0x00000001");
    }
}
