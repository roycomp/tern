// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! An on-screen keyboard, as decisions, no drawing (docs/ui/design.md, "Settings"): a grid of
//! keys from a [`Layout`], the text typed, the focus on a key, Shift, and a mask for a secret.
//! Settings uses it for a service's key and for a text with nothing to suggest (a Radarr's or
//! a Sonarr's URL with its own layout, [`URL`]), a media
//! source's editor for its host, path, name, user and password ([`SOURCE`]); Search with
//! its own layout ([`SEARCH`]: the letters, then the digits, no Done: what is typed is searched
//! as it is typed). Where it is drawn is `layout::settings_pane`'s and `layout::search`'s.
//!
//! Keys, remote first: the arrows move the focus over the keys (Up and Down to the key nearest
//! the same place in the next row; Left and Right along the row, round from one end to the
//! other), OK presses the focused key, Back cancels: nothing typed is kept. A digit key (the
//! remote's or a keyboard's number keys) types its digit wherever the focus is. Shift turns
//! the letters to capitals until it is pressed again. Done hands the text over.
//!
//! A masked text shows as dots, its last character in the clear for [`REVEAL`] after it is
//! typed, then a dot too (a password's never: [`Keyboard::unrevealed`]); the text is never
//! in this type's `Debug`, whatever the mask.

use std::time::Duration;

/// How long the last character typed shows in the clear in a masked text.
pub const REVEAL: Duration = Duration::from_millis(1500);
/// The most characters a text takes (a service's key is well under it).
pub const MAX_CHARS: usize = 256;
/// A masked character.
pub const DOT: char = '\u{2022}';

/// A key of the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cap {
    /// Types its character (a letter in capitals while Shift is on).
    Char(char),
    Space,
    /// Capitals on or off.
    Shift,
    /// The last character off.
    Delete,
    /// Everything typed off.
    Clear,
    /// Leaves without a change.
    Cancel,
    /// Hands the text over.
    Done,
}

/// The keys, row by row, each with its width in columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub rows: &'static [&'static [(Cap, u8)]],
}

impl Layout {
    /// The widest row's columns.
    pub fn columns(&self) -> u8 {
        self.rows
            .iter()
            .map(|r| r.iter().map(|(_, w)| *w).sum::<u8>())
            .max()
            .unwrap_or(1)
    }
}

const fn c(ch: char) -> (Cap, u8) {
    (Cap::Char(ch), 1)
}

/// A service's key (TMDB's, MDBList's): letters in both cases, digits, `-` and `_`; no space.
pub const KEY: Layout = Layout {
    rows: &[
        &[
            c('1'),
            c('2'),
            c('3'),
            c('4'),
            c('5'),
            c('6'),
            c('7'),
            c('8'),
            c('9'),
            c('0'),
        ],
        &[
            c('q'),
            c('w'),
            c('e'),
            c('r'),
            c('t'),
            c('y'),
            c('u'),
            c('i'),
            c('o'),
            c('p'),
        ],
        &[
            c('a'),
            c('s'),
            c('d'),
            c('f'),
            c('g'),
            c('h'),
            c('j'),
            c('k'),
            c('l'),
            c('-'),
        ],
        &[
            c('z'),
            c('x'),
            c('c'),
            c('v'),
            c('b'),
            c('n'),
            c('m'),
            c('_'),
            c('.'),
            c(':'),
        ],
        &[
            (Cap::Shift, 2),
            (Cap::Delete, 2),
            (Cap::Clear, 2),
            (Cap::Cancel, 2),
            (Cap::Done, 2),
        ],
    ],
};

/// Text (a setting's words, a search): [`KEY`]'s keys with a space, a comma and a slash.
pub const TEXT: Layout = Layout {
    rows: &[
        KEY.rows[0],
        KEY.rows[1],
        KEY.rows[2],
        &[
            c('z'),
            c('x'),
            c('c'),
            c('v'),
            c('b'),
            c('n'),
            c('m'),
            c('_'),
            c(','),
            c('/'),
        ],
        &[
            (Cap::Shift, 2),
            (Cap::Space, 2),
            (Cap::Delete, 2),
            (Cap::Cancel, 2),
            (Cap::Done, 2),
        ],
    ],
};

/// A media source's fields (a host, a path, a name, a user, a password): [`KEY`]'s letters
/// and digits, with `-`, `_`, `.` and `:` beside them, a row of the other characters a host
/// or a path takes (`/ + @ = ~`) and a few more a password may have, and Space.
pub const SOURCE: Layout = Layout {
    rows: &[
        KEY.rows[0],
        KEY.rows[1],
        KEY.rows[2],
        KEY.rows[3],
        &[
            c('/'),
            c('+'),
            c('@'),
            c('='),
            c('~'),
            c('!'),
            c('#'),
            c('$'),
            c('&'),
            c('*'),
        ],
        &[
            (Cap::Shift, 2),
            (Cap::Space, 2),
            (Cap::Delete, 2),
            (Cap::Cancel, 2),
            (Cap::Done, 2),
        ],
    ],
};

/// A Radarr's or a Sonarr's URL: [`KEY`]'s letters and digits with `-`, `_`, `.` and `:`,
/// a row of the other characters an address takes (`/ ? = & % ~ @`, and `[ ]` around an
/// IPv6 one); no Space (a URL has none).
pub const URL: Layout = Layout {
    rows: &[
        KEY.rows[0],
        KEY.rows[1],
        KEY.rows[2],
        KEY.rows[3],
        &[
            c('/'),
            c('?'),
            c('='),
            c('&'),
            c('%'),
            c('~'),
            c('@'),
            c('['),
            c(']'),
            c('+'),
        ],
        KEY.rows[4],
    ],
};

/// Search's: the letters in their order, then the digits, six a row; Space, Delete and
/// Clear. No Shift (a search ignores case), no Cancel and no Done (each key typed searches).
pub const SEARCH: Layout = Layout {
    rows: &[
        &[c('a'), c('b'), c('c'), c('d'), c('e'), c('f')],
        &[c('g'), c('h'), c('i'), c('j'), c('k'), c('l')],
        &[c('m'), c('n'), c('o'), c('p'), c('q'), c('r')],
        &[c('s'), c('t'), c('u'), c('v'), c('w'), c('x')],
        &[c('y'), c('z'), c('1'), c('2'), c('3'), c('4')],
        &[c('5'), c('6'), c('7'), c('8'), c('9'), c('0')],
        &[(Cap::Space, 2), (Cap::Delete, 2), (Cap::Clear, 2)],
    ],
};

/// The keys the keyboard takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Up,
    Down,
    Left,
    Right,
    Ok,
    Back,
    /// A character from a key that carries one (a digit key).
    Char(char),
}

/// What a press did.
#[derive(Clone, PartialEq, Eq)]
pub enum Step {
    /// Moved, typed or nothing: the keyboard stays.
    Stay,
    /// Cancel or Back: closed, nothing kept.
    Cancel,
    /// Done: the text typed.
    Done(String),
}

impl std::fmt::Debug for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Step::Stay => f.write_str("Stay"),
            Step::Cancel => f.write_str("Cancel"),
            Step::Done(t) => write!(f, "Done(<{} characters>)", t.chars().count()),
        }
    }
}

/// A key as it shows.
#[derive(Clone, Debug, PartialEq)]
pub struct CapView {
    pub cap: Cap,
    pub label: String,
    /// Its row, its first column and its width in columns.
    pub row: usize,
    pub col: u8,
    pub width: u8,
    pub focused: bool,
    /// Shift while it is on.
    pub on: bool,
}

/// The keyboard: its layout, the text typed, the focus.
#[derive(Clone, PartialEq, Eq)]
pub struct Keyboard {
    pub layout: Layout,
    /// A secret: shown as dots.
    pub mask: bool,
    text: Vec<char>,
    pub shift: bool,
    /// The focused key: its row and its place in the row.
    pub row: usize,
    pub at: usize,
    /// Until when the last character shows in the clear (masked only).
    reveal: Option<Duration>,
    /// A masked text's last character shows in the clear when typed (not a password's).
    peek: bool,
}

impl std::fmt::Debug for Keyboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Keyboard")
            .field("mask", &self.mask)
            .field("chars", &self.text.len())
            .field("shift", &self.shift)
            .field("row", &self.row)
            .field("at", &self.at)
            .finish_non_exhaustive()
    }
}

impl Keyboard {
    /// Open on `layout` with `text` typed already, the focus on the first key.
    pub fn new(layout: Layout, mask: bool, text: &str) -> Keyboard {
        Keyboard {
            layout,
            mask,
            text: text.chars().take(MAX_CHARS).collect(),
            shift: false,
            row: 0,
            at: 0,
            reveal: None,
            peek: true,
        }
    }

    /// The same keyboard, its masked text never shown in the clear, not even the character
    /// just typed (a password).
    pub fn unrevealed(mut self) -> Keyboard {
        self.peek = false;
        self
    }

    /// The text typed.
    pub fn text(&self) -> String {
        self.text.iter().collect()
    }

    /// Whether the focused key is the last of its row (the Search tab's results lie beyond).
    pub fn at_row_end(&self) -> bool {
        self.layout
            .rows
            .get(self.row)
            .is_none_or(|r| self.at + 1 >= r.len())
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.text.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// The text as it shows: masked, dots but for the last character while it is revealed.
    pub fn shown(&self) -> String {
        if !self.mask {
            return self.text();
        }
        let n = self.text.len();
        self.text
            .iter()
            .enumerate()
            .map(|(i, ch)| {
                if i + 1 == n && self.reveal.is_some() {
                    *ch
                } else {
                    DOT
                }
            })
            .collect()
    }

    /// When the character revealed turns into a dot.
    pub fn deadline(&self) -> Option<Duration> {
        self.reveal
    }

    /// The time moved on: whether what shows changed.
    pub fn tick(&mut self, now: Duration) -> bool {
        if self.reveal.is_some_and(|t| now >= t) {
            self.reveal = None;
            return true;
        }
        false
    }

    fn cap(&self) -> Option<Cap> {
        self.layout
            .rows
            .get(self.row)
            .and_then(|r| r.get(self.at))
            .map(|(cap, _)| *cap)
    }

    /// The column a key of `row` starts at, and its width.
    fn span(&self, row: usize, at: usize) -> (u8, u8) {
        let Some(r) = self.layout.rows.get(row) else {
            return (0, 1);
        };
        let start = r.iter().take(at).map(|(_, w)| *w).sum();
        (start, r.get(at).map_or(1, |(_, w)| *w))
    }

    /// The key of `row` under the middle of the key focused now.
    fn nearest(&self, row: usize) -> usize {
        let (start, w) = self.span(self.row, self.at);
        let middle = u16::from(start) * 2 + u16::from(w);
        let Some(r) = self.layout.rows.get(row) else {
            return 0;
        };
        let mut col = 0u16;
        for (i, (_, w)) in r.iter().enumerate() {
            let end = col + u16::from(*w);
            if middle < end * 2 {
                return i;
            }
            col = end;
        }
        r.len().saturating_sub(1)
    }

    fn put(&mut self, ch: char, now: Duration) {
        if self.text.len() >= MAX_CHARS {
            return;
        }
        self.text.push(ch);
        self.reveal = (self.mask && self.peek).then_some(now + REVEAL);
    }

    /// A key, at `now`.
    pub fn press(&mut self, p: Press, now: Duration) -> Step {
        let rows = self.layout.rows.len();
        match p {
            Press::Up => {
                if self.row > 0 {
                    let to = self.row - 1;
                    self.at = self.nearest(to);
                    self.row = to;
                }
            }
            Press::Down => {
                if self.row + 1 < rows {
                    let to = self.row + 1;
                    self.at = self.nearest(to);
                    self.row = to;
                }
            }
            Press::Left | Press::Right => {
                let n = self.layout.rows.get(self.row).map_or(1, |r| r.len()).max(1);
                self.at = if p == Press::Left {
                    (self.at + n - 1) % n
                } else {
                    (self.at + 1) % n
                };
            }
            Press::Back => return Step::Cancel,
            Press::Char(ch) => self.put(ch, now),
            Press::Ok => match self.cap() {
                Some(Cap::Char(ch)) => {
                    let ch = if self.shift {
                        ch.to_ascii_uppercase()
                    } else {
                        ch
                    };
                    self.put(ch, now);
                }
                Some(Cap::Space) => self.put(' ', now),
                Some(Cap::Shift) => self.shift = !self.shift,
                Some(Cap::Delete) => {
                    self.text.pop();
                    self.reveal = None;
                }
                Some(Cap::Clear) => {
                    self.text.clear();
                    self.reveal = None;
                }
                Some(Cap::Cancel) => return Step::Cancel,
                Some(Cap::Done) => return Step::Done(self.text()),
                None => {}
            },
        }
        Step::Stay
    }

    /// The keys as they show, row by row.
    pub fn caps(&self) -> Vec<CapView> {
        let mut out = Vec::new();
        for (row, r) in self.layout.rows.iter().enumerate() {
            let mut col = 0u8;
            for (at, (cap, w)) in r.iter().enumerate() {
                let label = match cap {
                    Cap::Char(ch) if self.shift => ch.to_ascii_uppercase().to_string(),
                    Cap::Char(ch) => ch.to_string(),
                    Cap::Space => "Space".to_string(),
                    Cap::Shift => "Shift".to_string(),
                    Cap::Delete => "Delete".to_string(),
                    Cap::Clear => "Clear".to_string(),
                    Cap::Cancel => "Cancel".to_string(),
                    Cap::Done => "Done".to_string(),
                };
                out.push(CapView {
                    cap: *cap,
                    label,
                    row,
                    col,
                    width: *w,
                    focused: row == self.row && at == self.at,
                    on: *cap == Cap::Shift && self.shift,
                });
                col += w;
            }
        }
        out
    }

    /// The focused key's first column and width (where the lens goes).
    pub fn focus_span(&self) -> (u8, u8) {
        self.span(self.row, self.at)
    }
}

#[cfg(test)]
mod tests;
