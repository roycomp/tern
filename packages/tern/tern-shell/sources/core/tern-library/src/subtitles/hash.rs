// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A film's fingerprint, as OpenSubtitles.com knows files (its `moviehash`,
//! <https://opensubtitles.github.io/oshash>): the file's size plus each little-endian 64-bit
//! word of its first and its last 64 KiB, wrapping. Two short reads, whatever the file's size.

use std::io::{self, Read, Seek, SeekFrom};

/// What is read at either end.
pub const CHUNK: u64 = 65_536;
/// A shorter file has no fingerprint.
pub const MIN_SIZE: u64 = 2 * CHUNK;
/// What one read asks for: small, so the player's own reads of the same share go between.
const PIECE: usize = 16 * 1024;

/// The fingerprint of a file of `size` bytes: 16 lower-case hexadecimal digits; none for one
/// shorter than [`MIN_SIZE`].
pub fn of<F: Read + Seek>(file: &mut F, size: u64) -> io::Result<Option<String>> {
    if size < MIN_SIZE {
        return Ok(None);
    }
    let mut sum = size;
    for from in [0, size - CHUNK] {
        file.seek(SeekFrom::Start(from))?;
        let mut buf = [0u8; PIECE];
        for _ in 0..CHUNK / PIECE as u64 {
            file.read_exact(&mut buf)?;
            for word in buf.as_chunks::<8>().0 {
                sum = sum.wrapping_add(u64::from_le_bytes(*word));
            }
        }
    }
    Ok(Some(format!("{sum:016x}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn hash(bytes: &[u8]) -> Option<String> {
        of(&mut Cursor::new(bytes), bytes.len() as u64).expect("read")
    }

    #[test]
    fn the_size_and_the_words_of_both_ends() {
        // nothing but zeros: the size alone
        assert_eq!(
            hash(&vec![0; 131_072]).as_deref(),
            Some("0000000000020000"),
            "the smallest there is"
        );
        assert_eq!(hash(&vec![0; 131_071]), None);
        assert_eq!(hash(&[]), None);
        // little-endian words, one at either end, and what lies between not read
        let mut f = vec![0u8; 200_000];
        f[0] = 1;
        f[8 + 1] = 2;
        f[100_000] = 0xff;
        let last = f.len() - 8;
        f[last + 7] = 0x10;
        assert_eq!(
            hash(&f),
            Some(format!(
                "{:016x}",
                200_000u64 + 1 + 0x200 + 0x1000_0000_0000_0000
            ))
        );
        // both ends of a file of 128 KiB and a half overlap nothing; a word may straddle
        let mut f = vec![0u8; 131_072 + 5];
        f[65_536] = 7;
        // the last chunk starts at byte 65,541
        f[65_541] = 9;
        assert_eq!(hash(&f), Some(format!("{:016x}", 131_077u64 + 9)));
    }

    #[test]
    fn it_wraps() {
        // 16,384 words of all ones: each is one less
        let f = vec![0xffu8; 131_072];
        assert_eq!(
            hash(&f),
            Some(format!("{:016x}", 131_072u64.wrapping_sub(16_384)))
        );
    }

    /// A file that is shorter than its `stat` said (cut while it is read) is an error, not a
    /// wrong fingerprint.
    #[test]
    fn a_file_cut_short_is_an_error() {
        let f = vec![0u8; 140_000];
        let e = of(&mut Cursor::new(&f), 150_000).expect_err("short");
        assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof);
    }

    /// Two 64 KiB ends of a file of 5 GB: only they are read.
    #[test]
    fn only_128_kib_are_read_of_a_large_file() {
        struct Large {
            at: u64,
            read: u64,
        }
        impl Read for Large {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                assert!(buf.len() <= PIECE);
                assert!(self.at + buf.len() as u64 <= 5_000_000_000);
                buf.fill(0);
                self.at += buf.len() as u64;
                self.read += buf.len() as u64;
                Ok(buf.len())
            }
        }
        impl Seek for Large {
            fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
                match pos {
                    SeekFrom::Start(n) => self.at = n,
                    SeekFrom::End(_) | SeekFrom::Current(_) => panic!("from the start only"),
                }
                Ok(self.at)
            }
        }
        let mut f = Large { at: 0, read: 0 };
        assert_eq!(
            of(&mut f, 5_000_000_000).expect("read"),
            Some(format!("{:016x}", 5_000_000_000u64))
        );
        assert_eq!(f.read, 131_072);
    }
}
