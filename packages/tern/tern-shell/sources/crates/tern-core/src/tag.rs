// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Text a file says about itself (a stream's language and title, a chapter's title), made fit
//! to log and to show. It comes from the file, so it is bounded and holds no control
//! characters: a title can't break a journal line in two, and a huge one can't stall the
//! status the UI reads ten times a second.

/// The most characters kept of one tag.
pub const MAX_CHARS: usize = 200;

/// `raw` with each run of control characters and white space as one space, trimmed, and cut
/// to `max_chars` characters, the last of them "…" when something was cut.
pub fn clean(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut kept = 0;
    let mut space = false;
    let mut words = raw
        .split(|c: char| c.is_control() || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .flat_map(|w| {
            let gap = space.then_some(' ');
            space = true;
            gap.into_iter().chain(w.chars())
        })
        .peekable();
    while let Some(c) = words.next() {
        if kept + 1 == max_chars && words.peek().is_some() {
            out.push('…');
            return out;
        }
        if kept == max_chars {
            return out;
        }
        out.push(c);
        kept += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_characters_and_runs_of_space_become_one_space() {
        assert_eq!(
            clean("  English\tAtmos \n\r 7.1 ", MAX_CHARS),
            "English Atmos 7.1"
        );
        assert_eq!(clean("a\u{1b}[31mred\u{7}", MAX_CHARS), "a [31mred");
        assert_eq!(clean("\n\t ", MAX_CHARS), "");
        assert_eq!(clean("", MAX_CHARS), "");
        assert_eq!(clean("Kapitel ä ü", MAX_CHARS), "Kapitel ä ü");
    }

    #[test]
    fn long_text_is_cut_with_a_mark() {
        let long = "é".repeat(10_000);
        let c = clean(&long, MAX_CHARS);
        assert_eq!(c.chars().count(), MAX_CHARS);
        assert!(c.ends_with('…'));
        // exactly the limit is kept whole
        let exact = "x".repeat(MAX_CHARS);
        assert_eq!(clean(&exact, MAX_CHARS), exact);
        assert_eq!(clean("abc", 0), "");
        assert_eq!(clean("abcd", 3), "ab…");
        assert_eq!(clean("a  b", 3), "a b");
    }
}
