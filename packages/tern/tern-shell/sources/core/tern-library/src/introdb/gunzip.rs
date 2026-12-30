// SPDX-License-Identifier: MIT AND Zlib
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)
//
// `Code::new`'s check of the lengths and `Code::long_symbol` are rewritten in Rust, and
// altered, from `construct` and `decode` of puff.c in zlib's contrib/puff, which is:
//
//   Copyright (C) 2002-2013 Mark Adler, all rights reserved
//
//   This software is provided 'as-is', without any express or implied warranty. In no event
//   will the author be held liable for any damages arising from the use of this software.
//
//   Permission is granted to anyone to use this software for any purpose, including
//   commercial applications, and to alter it and redistribute it freely, subject to the
//   following restrictions:
//
//   1. The origin of this software must not be misrepresented; you must not claim that you
//      wrote the original software. If you use this software in a product, an
//      acknowledgment in the product documentation would be appreciated but is not required.
//   2. Altered source versions must be plainly marked as such, and must not be
//      misrepresented as being the original software.
//   3. This notice may not be removed or altered from any source distribution.

//! A gzip file read as it is inflated (RFC 1951 and 1952), in safe code: [`Gunzip`] is a
//! reader over a reader, holding the last 32 KB and a piece more, never the whole.
//!
//! - **Bounded:** what comes out is at most the length asked for at [`Gunzip::new`]; a file
//!   that inflates to more is an error once it gets there, not a full memory.
//! - **Damaged input is an error, never a panic or an endless loop** (the tests feed it cut,
//!   flipped and random bytes): each step takes input or gives output. The checksum and the
//!   length at a member's end are checked, so what was read to its end is what was packed.
//!   A reader that stops before the end has only the format's own checks.
//! - Several members one after another read as one, as RFC 1952 has it (2.2).
//!
//! The Huffman codes up to [`FAST`] bits are looked up in a table, the longer ones counted
//! out bit by bit (RFC 1951, 3.2.2).

use std::io::{self, BufRead, Read};

/// How far back a copy reaches at most (RFC 1951, 2).
const WINDOW: usize = 32 << 10;
/// What is inflated at a time, at least.
const PIECE: usize = 64 << 10;
/// The longest code (3.2.7), and those looked up at once.
const MAX_BITS: usize = 15;
const FAST: u32 = 10;
/// The symbol that ends a block.
const END: u16 = 256;

/// A length symbol's first length and its extra bits, from 257 on (3.2.5).
const LENGTHS: [(u16, u8); 29] = [
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 0),
    (7, 0),
    (8, 0),
    (9, 0),
    (10, 0),
    (11, 1),
    (13, 1),
    (15, 1),
    (17, 1),
    (19, 2),
    (23, 2),
    (27, 2),
    (31, 2),
    (35, 3),
    (43, 3),
    (51, 3),
    (59, 3),
    (67, 4),
    (83, 4),
    (99, 4),
    (115, 4),
    (131, 5),
    (163, 5),
    (195, 5),
    (227, 5),
    (258, 0),
];

/// A distance symbol's first distance and its extra bits (3.2.5).
const DISTANCES: [(u16, u8); 30] = [
    (1, 0),
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 1),
    (7, 1),
    (9, 2),
    (13, 2),
    (17, 3),
    (25, 3),
    (33, 4),
    (49, 4),
    (65, 5),
    (97, 5),
    (129, 6),
    (193, 6),
    (257, 7),
    (385, 7),
    (513, 8),
    (769, 8),
    (1025, 9),
    (1537, 9),
    (2049, 10),
    (3073, 10),
    (4097, 11),
    (6145, 11),
    (8193, 12),
    (12289, 12),
    (16385, 13),
    (24577, 13),
];

/// The order the code lengths' own code lengths come in (3.2.7).
const ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

fn bad(why: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

fn cut() -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, "the gzip file ends early")
}

/// CRC-32's tables (RFC 1952, 8), for eight bytes at a time.
const CRC: [[u32; 256]; 8] = {
    let mut t = [[0u32; 256]; 8];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 == 1 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        t[0][n] = c;
        n += 1;
    }
    let mut n = 0;
    while n < 256 {
        let mut k = 1;
        while k < 8 {
            let before = t[k - 1][n];
            t[k][n] = t[0][(before & 0xff) as usize] ^ (before >> 8);
            k += 1;
        }
        n += 1;
    }
    t
};

/// CRC-32 of what gave `crc` (0 at the start) and then `bytes`.
pub fn crc32(crc: u32, bytes: &[u8]) -> u32 {
    let mut c = !crc;
    let (eights, rest) = bytes.as_chunks::<8>();
    for b in eights {
        let [b0, b1, b2, b3, b4, b5, b6, b7] = *b;
        let [c0, c1, c2, c3] = (c ^ u32::from_le_bytes([b0, b1, b2, b3])).to_le_bytes();
        c = CRC[7][usize::from(c0)]
            ^ CRC[6][usize::from(c1)]
            ^ CRC[5][usize::from(c2)]
            ^ CRC[4][usize::from(c3)]
            ^ CRC[3][usize::from(b4)]
            ^ CRC[2][usize::from(b5)]
            ^ CRC[1][usize::from(b6)]
            ^ CRC[0][usize::from(b7)];
    }
    for b in rest {
        c = CRC[0][usize::from(c as u8 ^ b)] ^ (c >> 8);
    }
    !c
}

/// A Huffman code (3.2.2).
struct Code {
    /// By the next [`FAST`] bits: the symbol in the low 9 bits, its code's length above; 0
    /// where the code is longer (or there is none).
    fast: Box<[u16; 1 << FAST]>,
    /// How many codes there are of each length, and the symbols in their codes' order.
    count: [u16; MAX_BITS + 1],
    symbols: [u16; 288],
}

impl Code {
    /// The code of `lengths` (each symbol's code's length; 0: none). One with more codes than
    /// its lengths leave room for is an error; one with fewer too, but for a single code of
    /// one bit, or none at all (a block with one distance, or with none).
    fn new(lengths: &[u8]) -> io::Result<Code> {
        let mut count = [0u16; MAX_BITS + 1];
        for &l in lengths {
            *count
                .get_mut(usize::from(l))
                .ok_or_else(|| bad("a Huffman code too long"))? += 1;
        }
        let none = count[0];
        count[0] = 0;
        let mut left = 1i32;
        for n in &count[1..] {
            left = (left << 1) - i32::from(*n);
            if left < 0 {
                return Err(bad("too many Huffman codes"));
            }
        }
        if left > 0 && usize::from(none + count[1]) != lengths.len() {
            return Err(bad("too few Huffman codes"));
        }
        // where each length's symbols start, and its first code
        let mut at = [0u16; MAX_BITS + 2];
        let mut next = [0u32; MAX_BITS + 2];
        for l in 1..=MAX_BITS {
            at[l + 1] = at[l] + count[l];
            next[l + 1] = (next[l] + u32::from(count[l])) << 1;
        }
        let mut code = Code {
            fast: Box::new([0; 1 << FAST]),
            count,
            symbols: [0; 288],
        };
        for (symbol, &l) in (0u16..).zip(lengths) {
            let len = usize::from(l);
            if len == 0 {
                continue;
            }
            if let Some(s) = code.symbols.get_mut(usize::from(at[len])) {
                *s = symbol;
            }
            at[len] += 1;
            let bits = next[len];
            next[len] += 1;
            if u32::from(l) <= FAST {
                // the code's bits come the first one lowest: every table entry that ends so
                let first = (bits.reverse_bits() >> (32 - u32::from(l))) as usize;
                for e in code.fast.iter_mut().skip(first).step_by(1 << l) {
                    *e = symbol | u16::from(l) << 9;
                }
            }
        }
        Ok(code)
    }

    /// The symbol `bits` start with, and its code's length.
    #[inline]
    fn symbol(&self, bits: u64) -> io::Result<(u16, u32)> {
        let e = self.fast[(bits & ((1 << FAST) - 1)) as usize];
        if e != 0 {
            return Ok((e & 0x1ff, u32::from(e >> 9)));
        }
        self.long_symbol(bits)
    }

    /// [`Code::symbol`] of a code longer than the table's: length by length, the codes of one
    /// length following one another.
    fn long_symbol(&self, bits: u64) -> io::Result<(u16, u32)> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..=MAX_BITS {
            code |= (bits >> (len - 1) & 1) as i32;
            let count = i32::from(self.count[len]);
            if code - first < count {
                let at = usize::try_from(index + code - first).unwrap_or(usize::MAX);
                let symbol = self.symbols.get(at).ok_or_else(|| bad("a bad code"))?;
                return Ok((*symbol, len as u32));
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(bad("a Huffman code there is none of"))
    }
}

/// Where the reader is in the file.
enum At {
    /// Before a member: its header comes (or, after the first, the file's end).
    Header {
        first: bool,
    },
    /// Before a block; the last one read said whether it ended the member.
    Block {
        last: bool,
    },
    /// In a stored block, this much of it left.
    Stored {
        left: usize,
        last: bool,
    },
    /// In a compressed block.
    Coded {
        codes: Box<(Code, Code)>,
        last: bool,
    },
    End,
}

/// The contents of a gzip file, read as they are inflated (the module's comment).
pub struct Gunzip<R> {
    input: R,
    buf: Box<[u8]>,
    /// What of `buf` is read already, and how much it holds.
    at: usize,
    len: usize,
    /// Bits taken from `buf` and not used yet, the next one lowest; none above `held`.
    bits: u64,
    held: u32,
    place: At,
    /// What was inflated: the last [`WINDOW`] before the piece at hand, and the piece.
    out: Vec<u8>,
    /// How much of `out` was given, and how much is in the checksum.
    given: usize,
    summed: usize,
    crc: u32,
    /// The member's length so far (as its end has it: modulo 2^32).
    size: u32,
    /// How much more may come out.
    room: u64,
}

impl<R: Read> Gunzip<R> {
    /// Reads `input`, a gzip file of at most `max` bytes once inflated.
    pub fn new(input: R, max: u64) -> Gunzip<R> {
        Gunzip {
            input,
            buf: vec![0; 32 << 10].into_boxed_slice(),
            at: 0,
            len: 0,
            bits: 0,
            held: 0,
            place: At::Header { first: true },
            out: Vec::with_capacity(WINDOW + PIECE + 512),
            given: 0,
            summed: 0,
            crc: 0,
            size: 0,
            room: max,
        }
    }

    /// Takes input until 56 bits or more are held, or it ends.
    #[inline]
    fn refill(&mut self) -> io::Result<()> {
        if let Some(next) = self.buf[self.at..self.len].first_chunk::<8>() {
            let n = (63 - self.held) / 8;
            let taken = u64::from_le_bytes(*next) & ((1u64 << (n * 8)) - 1);
            self.bits |= taken << self.held;
            self.held += n * 8;
            self.at += n as usize;
            return Ok(());
        }
        while self.held < 56 {
            if self.at == self.len {
                self.at = 0;
                self.len = 0;
                self.len = loop {
                    match self.input.read(&mut self.buf) {
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        n => break n?,
                    }
                };
                if self.len == 0 {
                    return Ok(());
                }
            }
            self.bits |= u64::from(self.buf[self.at]) << self.held;
            self.held += 8;
            self.at += 1;
        }
        Ok(())
    }

    /// Uses `n` bits held.
    #[inline]
    fn used(&mut self, n: u32) -> io::Result<()> {
        if n > self.held {
            return Err(cut());
        }
        self.bits >>= n;
        self.held -= n;
        Ok(())
    }

    /// The next `n` bits (16 at most), of those held.
    #[inline]
    fn held_bits(&mut self, n: u32) -> io::Result<u16> {
        let v = (self.bits & ((1 << n) - 1)) as u16;
        self.used(n)?;
        Ok(v)
    }

    /// The next `n` bits (16 at most).
    fn take(&mut self, n: u32) -> io::Result<u16> {
        if self.held < n {
            self.refill()?;
        }
        self.held_bits(n)
    }

    /// The next whole byte.
    fn byte(&mut self) -> io::Result<u8> {
        Ok(self.take(8)? as u8)
    }

    fn u32(&mut self) -> io::Result<u32> {
        let low = self.take(16)?;
        Ok(u32::from(low) | u32::from(self.take(16)?) << 16)
    }

    /// Lets the rest of a byte begun go.
    fn skip_to_byte(&mut self) -> io::Result<()> {
        self.used(self.held % 8)
    }

    /// Room for `n` more bytes.
    #[inline]
    fn claim(&mut self, n: usize) -> io::Result<()> {
        self.room = self
            .room
            .checked_sub(n as u64)
            .ok_or_else(|| bad("the gzip file holds more than is taken"))?;
        Ok(())
    }

    /// A member's header (RFC 1952, 2.3), or the file's end where a member may not follow.
    fn header(&mut self, first: bool) -> io::Result<()> {
        self.refill()?;
        if self.held == 0 && !first {
            self.place = At::End;
            return Ok(());
        }
        if self.byte()? != 0x1f || self.byte()? != 0x8b || self.byte()? != 8 {
            return Err(bad("not a gzip file"));
        }
        let flags = self.byte()?;
        if flags & 0xe0 != 0 {
            return Err(bad("a gzip header not known"));
        }
        // the time, the compression, the system
        for _ in 0..6 {
            self.byte()?;
        }
        if flags & 4 != 0 {
            for _ in 0..self.take(16)? {
                self.byte()?;
            }
        }
        // the file's name and the comment, each to its zero
        for flag in [8, 16] {
            if flags & flag != 0 {
                while self.byte()? != 0 {}
            }
        }
        if flags & 2 != 0 {
            self.take(16)?;
        }
        self.crc = 0;
        self.size = 0;
        self.place = At::Block { last: false };
        Ok(())
    }

    /// The checksum and the length over what came since.
    fn sum(&mut self) {
        let new = &self.out[self.summed..];
        self.crc = crc32(self.crc, new);
        self.size = self.size.wrapping_add(new.len() as u32);
        self.summed = self.out.len();
    }

    /// A member's end: its checksum and its length.
    fn trailer(&mut self) -> io::Result<()> {
        self.skip_to_byte()?;
        self.sum();
        if self.u32()? != self.crc || self.u32()? != self.size {
            return Err(bad("the gzip file's checksum is wrong"));
        }
        self.place = At::Header { first: false };
        Ok(())
    }

    /// A block's header (RFC 1951, 3.2.3).
    fn block(&mut self) -> io::Result<()> {
        let last = self.take(1)? == 1;
        self.place = match self.take(2)? {
            0 => {
                self.skip_to_byte()?;
                let (len, not) = (self.take(16)?, self.take(16)?);
                if len != !not {
                    return Err(bad("a stored block's length is wrong"));
                }
                At::Stored {
                    left: usize::from(len),
                    last,
                }
            }
            1 => {
                let mut lengths = [8u8; 288];
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                At::Coded {
                    codes: Box::new((Code::new(&lengths)?, Code::new(&[5; 32])?)),
                    last,
                }
            }
            2 => At::Coded {
                codes: Box::new(self.codes()?),
                last,
            },
            _ => return Err(bad("a block of no kind")),
        };
        Ok(())
    }

    /// A block's own codes (3.2.7).
    fn codes(&mut self) -> io::Result<(Code, Code)> {
        let literals = usize::from(self.take(5)?) + 257;
        let distances = usize::from(self.take(5)?) + 1;
        let given = usize::from(self.take(4)?) + 4;
        if literals > 286 || distances > 30 {
            return Err(bad("more Huffman codes than there are"));
        }
        let mut lengths = [0u8; 19];
        for at in &ORDER[..given] {
            lengths[*at] = self.take(3)? as u8;
        }
        let code = Code::new(&lengths)?;
        let mut lengths = [0u8; 286 + 30];
        let all = &mut lengths[..literals + distances];
        let mut at = 0;
        while at < all.len() {
            self.refill()?;
            let (symbol, len) = code.symbol(self.bits)?;
            self.used(len)?;
            let (length, times) = match symbol {
                0..16 => (symbol as u8, 1),
                16 => {
                    let before = at.checked_sub(1).and_then(|b| all.get(b));
                    let before = *before.ok_or_else(|| bad("a length repeated before any"))?;
                    (before, 3 + self.held_bits(2)?)
                }
                17 => (0, 3 + self.held_bits(3)?),
                _ => (0, 11 + self.held_bits(7)?),
            };
            let end = at + usize::from(times);
            all.get_mut(at..end)
                .ok_or_else(|| bad("more code lengths than codes"))?
                .fill(length);
            at = end;
        }
        let (literals, distances) = all.split_at(literals);
        if literals.get(usize::from(END)) == Some(&0) {
            return Err(bad("a block without an end"));
        }
        Ok((Code::new(literals)?, Code::new(distances)?))
    }

    /// Bytes of a stored block (`left` of it to come) into the piece.
    fn stored(&mut self, left: usize) -> io::Result<usize> {
        // those among the bits held, then straight from the buffer
        if self.held > 0 {
            let b = self.byte()?;
            self.claim(1)?;
            self.out.push(b);
            return Ok(left - 1);
        }
        if self.at == self.len {
            self.refill()?;
            return if self.held == 0 { Err(cut()) } else { Ok(left) };
        }
        let n = left.min(self.len - self.at);
        self.claim(n)?;
        self.out.extend_from_slice(&self.buf[self.at..self.at + n]);
        self.at += n;
        Ok(left - n)
    }

    /// Symbols of a compressed block into the piece, until it is `full` or the block ends
    /// (then true).
    fn coded(&mut self, (literals, distances): &(Code, Code), full: usize) -> io::Result<bool> {
        while self.out.len() < full {
            // a length and a distance with their extra bits are 48 at most
            self.refill()?;
            let (symbol, len) = literals.symbol(self.bits)?;
            self.used(len)?;
            if symbol < END {
                self.claim(1)?;
                self.out.push(symbol as u8);
                continue;
            }
            if symbol == END {
                return Ok(true);
            }
            let (base, extra) = *LENGTHS
                .get(usize::from(symbol - END - 1))
                .ok_or_else(|| bad("a length there is none of"))?;
            let length = usize::from(base + self.held_bits(u32::from(extra))?);
            let (symbol, len) = distances.symbol(self.bits)?;
            self.used(len)?;
            let (base, extra) = *DISTANCES
                .get(usize::from(symbol))
                .ok_or_else(|| bad("a distance there is none of"))?;
            let back = usize::from(base + self.held_bits(u32::from(extra))?);
            let from = self
                .out
                .len()
                .checked_sub(back)
                .ok_or_else(|| bad("a copy from before the start"))?;
            self.claim(length)?;
            // a copy may reach into itself: what it repeats doubles each time
            let mut left = length;
            while left > 0 {
                let n = left.min(self.out.len() - from);
                self.out.extend_from_within(from..from + n);
                left -= n;
            }
        }
        Ok(false)
    }

    /// The next piece inflated, once the last was given; nothing more comes at the end.
    fn piece(&mut self) -> io::Result<()> {
        self.sum();
        let old = self.out.len().saturating_sub(WINDOW);
        self.out.drain(..old);
        self.given = self.out.len();
        self.summed = self.out.len();
        let full = self.given + PIECE;
        while self.out.len() < full {
            match std::mem::replace(&mut self.place, At::End) {
                At::End => break,
                At::Header { first } => self.header(first)?,
                At::Block { last: true } => self.trailer()?,
                At::Block { last: false } => self.block()?,
                At::Stored { left: 0, last } => self.place = At::Block { last },
                At::Stored { left, last } => {
                    let left = self.stored(left)?;
                    self.place = At::Stored { left, last };
                }
                At::Coded { codes, last } => {
                    let ended = self.coded(&codes, full)?;
                    self.place = if ended {
                        At::Block { last }
                    } else {
                        At::Coded { codes, last }
                    };
                }
            }
        }
        Ok(())
    }
}

impl<R: Read> BufRead for Gunzip<R> {
    /// What was inflated and not read yet; empty at the end. After an error the reader is at
    /// its end: what came before the error was given already, or is lost.
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.given == self.out.len()
            && let Err(e) = self.piece()
        {
            self.place = At::End;
            self.out.clear();
            self.given = 0;
            self.summed = 0;
            return Err(e);
        }
        Ok(&self.out[self.given..])
    }

    fn consume(&mut self, n: usize) {
        self.given = (self.given + n).min(self.out.len());
    }
}

impl<R: Read> Read for Gunzip<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let ready = self.fill_buf()?;
        let n = ready.len().min(buf.len());
        buf[..n].copy_from_slice(&ready[..n]);
        self.consume(n);
        Ok(n)
    }
}

#[cfg(test)]
pub(crate) mod tests;
