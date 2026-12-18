// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! QR codes (ISO/IEC 18004), as far as Tern needs them: the setup page's address for a phone
//! to scan (docs/decisions/0017-phone-setup-first-boot-and-ssh.md, point 2). Byte mode only,
//! error correction level M (about 15 % of the symbol may be lost), versions 1 to
//! [`MAX_VERSION`] (21 to 57 modules a side, up to [`MAX_BYTES`] bytes), the smallest version
//! the data fits, and the mask the standard's four penalty rules score lowest.
//!
//! [`encode`] is a pure function: bytes in, a square of modules out ([`Qr`]: dark or light,
//! row by row, without the quiet zone, which whoever draws it adds: 4 modules of light on
//! every side). No ECI header: a URL is ASCII.
//!
//! The steps, as the standard has them: the bit stream (mode `0100`, the count in 8 bits, or 16
//! from version 10, the bytes, a terminator of up to 4 zeros, zeros to the byte, then the pad
//! bytes `0xEC` `0x11` in turn) cut into the version's blocks, each given its Reed-Solomon
//! error-correction codewords (GF(256) over `x^8 + x^4 + x^3 + x^2 + 1`, the generator's roots
//! `α^0` to `α^(n-1)`), the blocks' codewords interleaved, data then error correction; then the
//! function patterns (finders with their separators, timing, alignment, the dark module, the
//! format and version information), the codewords placed in two-module columns from the
//! bottom right, up and down in turn, skipping the vertical timing column, and the mask chosen.
//!
//! The mask is scored on the whole symbol with its format information drawn (as ZXing and
//! Nayuki's encoder do): rule 1, each run of 5 or more modules of one colour in a row or a
//! column, 3 plus 1 for each module past 5; rule 2, each 2 × 2 block of one colour, 3; rule 3,
//! each `1:1:3:1:1` dark-light pattern with 4 light modules before or after it in a row or a
//! column (outside the symbol counting as light), 40; rule 4, 10 for each full 5 % the dark
//! modules' share is away from 50 %. The lowest wins, the lower mask on a tie. (segno, the
//! reference the tests' fixtures come from, scores before the format information is drawn, so
//! its choice may differ; both are valid symbols: a reader reads the mask from the format.)

/// The largest version made: 57 × 57 modules.
pub const MAX_VERSION: u8 = 10;
/// The most bytes a symbol holds (version 10, level M).
pub const MAX_BYTES: usize = 213;

/// Data codewords at level M, versions 1 to 10.
const DATA_CODEWORDS: [usize; 10] = [16, 28, 44, 64, 86, 108, 124, 154, 182, 216];
/// Error-correction codewords per block at level M.
const EC_PER_BLOCK: [usize; 10] = [10, 16, 26, 18, 24, 16, 18, 22, 22, 26];
/// Blocks at level M.
const BLOCKS: [usize; 10] = [1, 1, 1, 2, 2, 4, 4, 4, 5, 5];
/// The alignment patterns' centres (rows and columns alike), versions 2 to 10.
const ALIGNMENT: [&[usize]; 10] = [
    &[],
    &[6, 18],
    &[6, 22],
    &[6, 26],
    &[6, 30],
    &[6, 34],
    &[6, 22, 38],
    &[6, 24, 42],
    &[6, 26, 46],
    &[6, 28, 50],
];
/// Level M's two bits in the format information.
const LEVEL_M: u32 = 0b00;

/// Why there is no symbol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QrError {
    /// More than [`MAX_BYTES`].
    TooLong,
    /// A version or mask out of range (the tests' forced ones).
    BadChoice,
}

/// A symbol: its version, the mask chosen, and its modules, row by row (true: dark).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Qr {
    version: u8,
    mask: u8,
    size: usize,
    modules: Vec<bool>,
}

impl Qr {
    /// Modules a side: `17 + 4 × version`.
    pub fn size(&self) -> usize {
        self.size
    }

    pub fn version(&self) -> u8 {
        self.version
    }

    pub fn mask(&self) -> u8 {
        self.mask
    }

    /// Whether the module at column `x`, row `y` is dark (light outside the symbol).
    pub fn dark(&self, x: usize, y: usize) -> bool {
        x < self.size && y < self.size && self.modules[y * self.size + x]
    }

    /// Every module, row by row from the top, each row from the left.
    pub fn modules(&self) -> &[bool] {
        &self.modules
    }

    /// Into its modules, row by row.
    pub fn into_modules(self) -> Vec<bool> {
        self.modules
    }
}

/// `data` as a QR code (the module's comment): the smallest version it fits, the best mask.
pub fn encode(data: &[u8]) -> Result<Qr, QrError> {
    encode_with(data, None, None)
}

/// [`encode`] with the version or the mask forced (a version too small for `data` is refused
/// [`QrError::TooLong`]).
pub fn encode_with(data: &[u8], version: Option<u8>, mask: Option<u8>) -> Result<Qr, QrError> {
    if version.is_some_and(|v| !(1..=MAX_VERSION).contains(&v)) || mask.is_some_and(|m| m > 7) {
        return Err(QrError::BadChoice);
    }
    let version = match version {
        Some(v) if data.len() <= capacity(v) => v,
        Some(_) => return Err(QrError::TooLong),
        None => (1..=MAX_VERSION)
            .find(|&v| data.len() <= capacity(v))
            .ok_or(QrError::TooLong)?,
    };
    let codewords = with_error_correction(version, &bit_stream(version, data));
    let mut grid = Grid::new(version);
    grid.function_patterns();
    grid.place(&codewords);
    let mask = match mask {
        Some(m) => m,
        None => (0..8)
            .min_by_key(|&m| {
                let mut trial = grid.clone();
                trial.finish(m);
                penalty(&trial.modules, trial.size)
            })
            .unwrap_or(0),
    };
    grid.finish(mask);
    Ok(Qr {
        version,
        mask,
        size: grid.size,
        modules: grid.modules,
    })
}

/// The bytes version `v` holds at level M.
pub fn capacity(v: u8) -> usize {
    let cw = DATA_CODEWORDS[usize::from(v - 1)];
    (cw * 8 - 4 - count_bits(v)) / 8
}

fn count_bits(v: u8) -> usize {
    if v < 10 { 8 } else { 16 }
}

/// Bits, most significant first, into bytes.
struct Bits {
    bytes: Vec<u8>,
    len: usize,
}

impl Bits {
    fn push(&mut self, value: u32, n: usize) {
        for i in (0..n).rev() {
            if self.len.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if (value >> i) & 1 == 1
                && let Some(last) = self.bytes.last_mut()
            {
                *last |= 0x80 >> (self.len % 8);
            }
            self.len += 1;
        }
    }
}

/// The data codewords: mode, count, bytes, terminator, padding.
fn bit_stream(v: u8, data: &[u8]) -> Vec<u8> {
    let total = DATA_CODEWORDS[usize::from(v - 1)];
    let mut bits = Bits {
        bytes: Vec::with_capacity(total),
        len: 0,
    };
    bits.push(0b0100, 4);
    // capacity() keeps the length within the count's bits
    bits.push(data.len() as u32, count_bits(v));
    for &b in data {
        bits.push(u32::from(b), 8);
    }
    let room = total * 8 - bits.len;
    bits.push(0, room.min(4));
    let to_byte = (8 - bits.len % 8) % 8;
    bits.push(0, to_byte);
    let mut pad = [0xEC_u8, 0x11].into_iter().cycle();
    while bits.bytes.len() < total {
        bits.bytes.push(pad.next().unwrap_or(0xEC));
    }
    bits.bytes
}

/// GF(256)'s powers of α and their logarithms.
struct Field {
    exp: [u8; 255],
    log: [u8; 256],
}

const FIELD: Field = {
    let mut exp = [0u8; 255];
    let mut log = [0u8; 256];
    let mut x: u32 = 1;
    let mut i = 0;
    while i < 255 {
        exp[i] = x as u8;
        log[x as usize] = i as u8;
        x <<= 1;
        if x & 0x100 != 0 {
            x ^= 0x11D;
        }
        i += 1;
    }
    Field { exp, log }
};

fn mul(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        return 0;
    }
    let l = usize::from(FIELD.log[usize::from(a)]) + usize::from(FIELD.log[usize::from(b)]);
    FIELD.exp[l % 255]
}

/// The generator of `n` error-correction codewords, highest power first (`g[0]` is 1).
fn generator(n: usize) -> Vec<u8> {
    let mut g = vec![1u8];
    for i in 0..n {
        let mut next = vec![0u8; g.len() + 1];
        for (j, &c) in g.iter().enumerate() {
            next[j] ^= c;
            next[j + 1] ^= mul(c, FIELD.exp[i % 255]);
        }
        g = next;
    }
    g
}

/// The error-correction codewords of one block.
fn remainder(data: &[u8], g: &[u8]) -> Vec<u8> {
    let n = g.len() - 1;
    let mut rem = vec![0u8; n];
    for &d in data {
        let factor = d ^ rem[0];
        rem.rotate_left(1);
        rem[n - 1] = 0;
        for (r, &c) in rem.iter_mut().zip(&g[1..]) {
            *r ^= mul(c, factor);
        }
    }
    rem
}

/// The data cut into the version's blocks, each with its error correction, interleaved.
fn with_error_correction(v: u8, data: &[u8]) -> Vec<u8> {
    let i = usize::from(v - 1);
    let (blocks, ec) = (BLOCKS[i], EC_PER_BLOCK[i]);
    let short = data.len() / blocks;
    let long = data.len() % blocks;
    let g = generator(ec);
    let mut cut = Vec::with_capacity(blocks);
    let mut at = 0;
    for b in 0..blocks {
        let len = short + usize::from(b >= blocks - long);
        let block = &data[at..at + len];
        at += len;
        cut.push((block, remainder(block, &g)));
    }
    let mut out = Vec::with_capacity(data.len() + blocks * ec);
    for k in 0..=short {
        for (block, _) in &cut {
            if let Some(&c) = block.get(k) {
                out.push(c);
            }
        }
    }
    for k in 0..ec {
        for (_, rem) in &cut {
            out.push(rem[k]);
        }
    }
    out
}

/// The symbol being built: its modules and which are function patterns.
#[derive(Clone)]
struct Grid {
    version: u8,
    size: usize,
    modules: Vec<bool>,
    function: Vec<bool>,
}

impl Grid {
    fn new(version: u8) -> Grid {
        let size = 17 + 4 * usize::from(version);
        Grid {
            version,
            size,
            modules: vec![false; size * size],
            function: vec![false; size * size],
        }
    }

    fn set(&mut self, x: usize, y: usize, dark: bool) {
        let i = y * self.size + x;
        self.modules[i] = dark;
        self.function[i] = true;
    }

    fn function_patterns(&mut self) {
        let s = self.size;
        for i in 0..s {
            self.set(6, i, i % 2 == 0);
            self.set(i, 6, i % 2 == 0);
        }
        for (cx, cy) in [(3, 3), (s - 4, 3), (3, s - 4)] {
            self.finder(cx, cy);
        }
        let centres = ALIGNMENT[usize::from(self.version - 1)];
        let n = centres.len();
        for (a, &cy) in centres.iter().enumerate() {
            for (b, &cx) in centres.iter().enumerate() {
                let corner = (a == 0 && b == 0) || (a == 0 && b == n - 1) || (a == n - 1 && b == 0);
                if !corner {
                    self.alignment(cx, cy);
                }
            }
        }
        // reserved now, drawn with the mask
        self.format(0);
        self.version_info();
    }

    /// A finder centred at (`cx`, `cy`), with its separator (within the symbol).
    fn finder(&mut self, cx: usize, cy: usize) {
        for dy in -4isize..=4 {
            for dx in -4isize..=4 {
                let (x, y) = (cx as isize + dx, cy as isize + dy);
                if x < 0 || y < 0 || x >= self.size as isize || y >= self.size as isize {
                    continue;
                }
                let d = dx.abs().max(dy.abs());
                self.set(x as usize, y as usize, d != 2 && d != 4);
            }
        }
    }

    fn alignment(&mut self, cx: usize, cy: usize) {
        for dy in -2isize..=2 {
            for dx in -2isize..=2 {
                let d = dx.abs().max(dy.abs());
                self.set(
                    (cx as isize + dx) as usize,
                    (cy as isize + dy) as usize,
                    d != 1,
                );
            }
        }
    }

    /// The format information for `mask` (both copies) and the dark module.
    fn format(&mut self, mask: u8) {
        let data = (LEVEL_M << 3) | u32::from(mask);
        let mut rem = data;
        for _ in 0..10 {
            rem = (rem << 1) ^ ((rem >> 9) * 0x537);
        }
        let bits = ((data << 10) | rem) ^ 0x5412;
        let bit = |i: usize| (bits >> i) & 1 == 1;
        let s = self.size;
        for i in 0..=5 {
            self.set(8, i, bit(i));
        }
        self.set(8, 7, bit(6));
        self.set(8, 8, bit(7));
        self.set(7, 8, bit(8));
        for i in 9..15 {
            self.set(14 - i, 8, bit(i));
        }
        for i in 0..8 {
            self.set(s - 1 - i, 8, bit(i));
        }
        for i in 8..15 {
            self.set(8, s - 15 + i, bit(i));
        }
        self.set(8, s - 8, true);
    }

    /// The version information (versions 7 and up), both copies.
    fn version_info(&mut self) {
        if self.version < 7 {
            return;
        }
        let v = u32::from(self.version);
        let mut rem = v;
        for _ in 0..12 {
            rem = (rem << 1) ^ ((rem >> 11) * 0x1F25);
        }
        let bits = (v << 12) | rem;
        for i in 0..18 {
            let dark = (bits >> i) & 1 == 1;
            let a = self.size - 11 + i % 3;
            let b = i / 3;
            self.set(a, b, dark);
            self.set(b, a, dark);
        }
    }

    /// The codewords in the zigzag, from the bottom right; the remainder bits stay light.
    fn place(&mut self, codewords: &[u8]) {
        let s = self.size as isize;
        let total = codewords.len() * 8;
        let mut i = 0;
        let mut right = s - 1;
        while right >= 1 {
            if right == 6 {
                right = 5;
            }
            for vert in 0..s {
                for j in 0..2 {
                    let x = (right - j) as usize;
                    let upward = ((right + 1) & 2) == 0;
                    let y = (if upward { s - 1 - vert } else { vert }) as usize;
                    let at = y * self.size + x;
                    if !self.function[at] && i < total {
                        self.modules[at] = (codewords[i >> 3] >> (7 - (i & 7))) & 1 == 1;
                        i += 1;
                    }
                }
            }
            right -= 2;
        }
    }

    /// The mask applied to the data modules and its format information drawn.
    fn finish(&mut self, mask: u8) {
        for y in 0..self.size {
            for x in 0..self.size {
                let at = y * self.size + x;
                if !self.function[at] && masked(mask, x, y) {
                    self.modules[at] = !self.modules[at];
                }
            }
        }
        self.format(mask);
    }
}

/// Whether mask `m` flips the module at column `x` (j), row `y` (i).
fn masked(m: u8, x: usize, y: usize) -> bool {
    let (i, j) = (y, x);
    match m {
        0 => (i + j) % 2 == 0,
        1 => i % 2 == 0,
        2 => j % 3 == 0,
        3 => (i + j) % 3 == 0,
        4 => (i / 2 + j / 3) % 2 == 0,
        5 => (i * j) % 2 + (i * j) % 3 == 0,
        6 => ((i * j) % 2 + (i * j) % 3) % 2 == 0,
        _ => ((i + j) % 2 + (i * j) % 3) % 2 == 0,
    }
}

/// The penalty score of a whole symbol (the module's comment).
pub(crate) fn penalty(modules: &[bool], size: usize) -> u32 {
    let at = |x: usize, y: usize| modules[y * size + x];
    let mut score = 0;
    let mut line = vec![false; size];
    for horizontal in [true, false] {
        for a in 0..size {
            for (b, m) in line.iter_mut().enumerate() {
                *m = if horizontal { at(b, a) } else { at(a, b) };
            }
            score += runs(&line) + finder_like(&line);
        }
    }
    for y in 0..size - 1 {
        for x in 0..size - 1 {
            let c = at(x, y);
            if at(x + 1, y) == c && at(x, y + 1) == c && at(x + 1, y + 1) == c {
                score += 3;
            }
        }
    }
    let dark = modules.iter().filter(|&&m| m).count() as u32;
    let total = (size * size) as u32;
    score + 10 * ((20 * dark).abs_diff(10 * total) / total)
}

/// Rule 1 in one line.
fn runs(line: &[bool]) -> u32 {
    let mut score = 0;
    let mut run = 0u32;
    for (k, &m) in line.iter().enumerate() {
        if k > 0 && m == line[k - 1] {
            run += 1;
        } else {
            run = 1;
        }
        let ends = k + 1 == line.len() || line[k + 1] != m;
        if ends && run >= 5 {
            score += run - 2;
        }
    }
    score
}

/// Rule 3 in one line: `1011101` with 4 light before or after (outside: light).
fn finder_like(line: &[bool]) -> u32 {
    const PATTERN: [bool; 7] = [true, false, true, true, true, false, true];
    let n = line.len();
    if n < 7 {
        return 0;
    }
    let light =
        |from: isize, to: isize| (from..to).all(|k| k < 0 || k >= n as isize || !line[k as usize]);
    let mut score = 0;
    for k in 0..=n.saturating_sub(7) {
        if line[k..k + 7] == PATTERN {
            let k = k as isize;
            if light(k - 4, k) || light(k + 7, k + 11) {
                score += 40;
            }
        }
    }
    score
}

#[cfg(test)]
mod tests;
