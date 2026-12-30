// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Packed by zlib from what the tests make again, then cut, flipped and filled with random
//! bytes: what comes out is what was packed, or an error.

use super::*;

/// A text of 20 bytes in a fixed block, the header with every field it may have.
const FIXED: &str = "1f8b081f0000000002ff030061626361206e616d65006120636f6d6d656e740012342b492dca53284121b800\
     9ca7c5bc14000000";

/// [`far`] in blocks with codes of their own: copies from nearly 32 KB back, a long run,
/// more than a piece.
const DYNAMIC: &str = "1f8b08000000000002ffedddc915ed261045d1881c8283a1478040340241f47e5eeb87e099cf1ed4f0569340\
     d5fb349f442866c8b8d238635ee6f68fddf2e94b04a5662836186364383b6563bed88f13fdb3f3b3f6556d07\
     fd3a75c718af2f9851e48a53db1a2eff8971ae59a41a45df3afa77b7756efd8bededea6e8e3ef2f2cf15af7e\
     56cceb9b53d6afb424fdd169eef1e93992342544b77751e191e9ba6513bd261f8ef226cdfaf8935cbea5b953\
     53f2d7dad51cc56bdaec7d46b7fcdbe629af7e4bd47bea115c34ed1751466f295c6b8fe2ad8f463a7fa6ae25\
     adb4638bd63779ffea6fe13883bf46aaf39d9fb876cfe76eaaa52887349fb9421adaecac9f2dad54c79e6d8b\
     7b5c8b39e7df2dd5a8313eb7f8edd067f15f5e72da2db65fa666ef5498a66e55cb50cf1767758f7c831efa51\
     33dfabb6fdfe7b68717b3fc69a52cea44f0bd7975bb3bf76765ff79bd66bf35e5a967786edcd6ec97d4f72eb\
     2c257a925f74df1d8509e9325b1ef91700000000000000000000000000000000000000000000000000000000\
     000000000000000000000000000000000000fc51f979ffbffb79ff3700000000000000000000000000000000\
     0000000000000000000000000000000000000000000000000000000000000000000000000000000000000000\
     0000000000000000000000000000000000000000000000000000000000000000000000000000000000f8cfdd\
     46289b54d7c3e76a667cdeb2bb0fbddddf742695bbafe645b9825821aeeaeae3db19deac617a323e8a54fa7d\
     96bf84f0bd2a6d53f6bdb4f5a63e756856871eb77b4f6c63aaa255387dd4e85b576a261f956f55be76cefae4\
     f5c4d487c85ee73d9489df598ffa8eefa1fd06d85e6cfdc86f0b7925efbb30c3b95f76b4f5b47e7de5bd5ab1\
     b6a859627853d222483b47ef7aab34e4d2557ec15a5de42547aaf9dc51e5a4dc5a4d57fdbee213d26fbbeedf\
     f89708d12f574671fd3a4f8b2b37afd73f077f752584930100";

/// [`near`] in a block with codes of its own, small enough to damage everywhere.
const NEAR: &str = "1f8b08000000000002ffddd0499245210800c1b38a33cf5944e1f4fdcfd1bb8ac85dc9e04d4ee886a0b6b40c\
     3dc27ef504d9f8e62b12d7c7ad4b048a39a085f493eabe85179e83ac75b7e43fcd0b0884235e46377ced2391\
     a336dfc01d57c9aebfd96f8b1b8b315dd63bb8db730b86fdb83c421f670eed5c64b32ee442e5d4386e6efd9d\
     a6891df8e97065e7d3da1694713c3b9066d6c62fab11d9822ddbfef4a817fd8c1c9c8976d2a6f2e232ab5f8e\
     1b7e598d474d7ab9d2f06e4ea85debd9a1323b0d410a459aa9904dbe87907829184cf24f5efd01ca78ee17f4\
     010000";

pub(crate) fn unhex(hex: &str) -> Vec<u8> {
    let digit = |b: &u8| char::from(*b).to_digit(16).expect("hexadecimal") as u8;
    hex.as_bytes()
        .chunks(2)
        .map(|p| digit(&p[0]) << 4 | digit(&p[1]))
        .collect()
}

/// `bytes` as a gzip file of stored blocks: what a test packs itself.
pub(crate) fn pack(bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255];
    let mut blocks = bytes.chunks(0xffff).peekable();
    if bytes.is_empty() {
        out.extend([1, 0, 0, 0xff, 0xff]);
    }
    while let Some(b) = blocks.next() {
        out.push(u8::from(blocks.peek().is_none()));
        let len = b.len() as u16;
        out.extend(len.to_le_bytes());
        out.extend((!len).to_le_bytes());
        out.extend(b);
    }
    out.extend(crc32(0, bytes).to_le_bytes());
    out.extend((bytes.len() as u32).to_le_bytes());
    out
}

/// A small generator of numbers, the same each time.
struct Random(u32);

impl Random {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
        self.0 >> 16
    }
}

/// `n` letters out of [`Random`].
fn letters(n: usize, seed: u32) -> Vec<u8> {
    let mut r = Random(seed);
    (0..n).map(|_| b'a' + (r.next() % 26) as u8).collect()
}

/// What [`DYNAMIC`] holds.
fn far() -> Vec<u8> {
    [
        letters(500, 1),
        vec![b'-'; 32_000],
        letters(500, 1),
        vec![b'='; 70_000],
        letters(300, 7),
    ]
    .concat()
}

/// What [`NEAR`] holds.
fn near() -> Vec<u8> {
    [letters(300, 2), letters(200, 2)].concat()
}

const MAX: u64 = 1 << 20;

fn unpack(packed: &[u8], max: u64) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    Gunzip::new(packed, max).read_to_end(&mut out)?;
    Ok(out)
}

/// A reader that gives one byte at a time.
struct Drip<'a>(&'a [u8]);

impl Read for Drip<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(1);
        self.0.read(&mut buf[..n])
    }
}

#[test]
fn the_checksum_is_crc_32() {
    assert_eq!(crc32(0, b"123456789"), 0xcbf4_3926);
    assert_eq!(crc32(0, b""), 0);
    // in pieces of any length: the same
    let all = letters(100, 3);
    for at in 0..all.len() {
        let (a, b) = all.split_at(at);
        assert_eq!(crc32(crc32(0, a), b), crc32(0, &all), "{at}");
    }
}

#[test]
fn each_kind_of_block_gives_what_was_packed() {
    let table = [
        ("fixed", unhex(FIXED), b"tern tern tern tern\n".to_vec()),
        ("dynamic", unhex(DYNAMIC), far()),
        ("near", unhex(NEAR), near()),
        ("stored", pack(&letters(200_000, 5)), letters(200_000, 5)),
        ("nothing", pack(b""), Vec::new()),
    ];
    for (name, packed, bytes) in &table {
        assert_eq!(unpack(packed, MAX).ok().as_ref(), Some(bytes), "{name}");
        // given a byte at a time, from the file and to the reader
        let mut slow = Vec::new();
        let mut from = Gunzip::new(Drip(packed), MAX);
        let mut b = [0u8];
        while from.read(&mut b).expect(name) == 1 {
            slow.push(b[0]);
        }
        assert!(slow == *bytes, "{name}, a byte at a time");
    }
    // one after another: as one
    let two: Vec<u8> = table.iter().flat_map(|(_, p, _)| p.clone()).collect();
    let all: Vec<u8> = table.iter().flat_map(|(_, _, b)| b.clone()).collect();
    assert!(unpack(&two, MAX).is_ok_and(|b| b == all));
}

#[test]
fn no_more_comes_out_than_is_taken() {
    for packed in [unhex(DYNAMIC), pack(&far())] {
        let len = far().len() as u64;
        assert!(unpack(&packed, len).is_ok());
        for max in [len - 1, 100_000, 1, 0] {
            // what comes before the limit is never more than it
            let mut out = Vec::new();
            let e = Gunzip::new(&packed[..], max).read_to_end(&mut out);
            assert_eq!(
                e.map_err(|e| e.kind()),
                Err(io::ErrorKind::InvalidData),
                "{max}"
            );
            assert!(out.len() as u64 <= max);
        }
    }
}

/// Every cut is an error; every flipped bit an error, or (in the header's time, system or
/// name) no change to what comes out.
#[test]
fn damage_is_an_error() {
    for (packed, bytes) in [
        (unhex(FIXED), unpack(&unhex(FIXED), MAX).expect("whole")),
        (unhex(NEAR), near()),
        (pack(&letters(300, 9)), letters(300, 9)),
    ] {
        for end in 0..packed.len() {
            assert!(unpack(&packed[..end], MAX).is_err(), "cut at {end}");
        }
        for bit in 0..packed.len() * 8 {
            let mut p = packed.clone();
            p[bit / 8] ^= 1 << (bit % 8);
            if let Ok(out) = unpack(&p, MAX) {
                assert!(out == bytes, "bit {bit} flipped unseen");
            }
        }
        // more after the end
        let more = [&packed[..], b"x"].concat();
        assert!(unpack(&more, MAX).is_err());
    }
}

/// Random bytes after a header, and after a block's own codes' start: an end, never a panic,
/// and never more than is taken.
#[test]
fn random_bytes_end() {
    let mut r = Random(42);
    for round in 0..3000usize {
        let mut p = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0];
        // a last block of each compressed kind, then any
        match round % 3 {
            0 => p.push(5 | (r.next() as u8) << 3),
            1 => p.push(3 | (r.next() as u8) << 3),
            _ => {}
        }
        p.extend((0..r.next() % 400).map(|_| r.next() as u8));
        let mut out = Vec::new();
        let _ = Gunzip::new(&p[..], 50_000).read_to_end(&mut out);
        assert!(out.len() <= 50_000);
        // after an error: at its end
        let mut g = Gunzip::new(&p[..], 50_000);
        while g.read(&mut [0; 512]).is_ok_and(|n| n > 0) {}
        let after = g.read(&mut [0; 512]);
        assert!(after.is_err() || after.is_ok_and(|n| n == 0));
    }
}

/// Codes that don't make a code: too many, too few, and those that may be few.
#[test]
fn codes_are_whole() {
    assert!(Code::new(&[1, 1]).is_ok());
    assert!(Code::new(&[1, 1, 1]).is_err(), "too many");
    assert!(Code::new(&[2, 2, 2]).is_err(), "too few");
    assert!(Code::new(&[0, 1, 0]).is_ok(), "one distance");
    assert!(
        Code::new(&[0, 0]).is_ok_and(|c| c.symbol(0).is_err()),
        "none"
    );
    assert!(Code::new(&[16]).is_err(), "too long");
    // longer than the table: 1, 2, 3 up to 15 bits, the last twice
    let long: Vec<u8> = (1..=15).chain([15]).collect();
    let code = Code::new(&long).expect("whole");
    for (symbol, len) in (0u16..).zip(&long) {
        // the code of length n is n - 1 ones and a zero; the very last all ones
        let ones = (1u64 << (len - 1)) - 1;
        let bits = if symbol == 15 { 0x7fff } else { ones };
        assert_eq!(code.symbol(bits).ok(), Some((symbol, u32::from(*len))));
    }
}

/// By hand, on a file of the tester's (`TERN_GUNZIP=<file>`): its length, its checksum and the
/// time it took, to hold against another program's.
#[test]
#[ignore = "takes a file of the tester's"]
fn a_file_by_hand() {
    let path = std::env::var("TERN_GUNZIP").expect("TERN_GUNZIP");
    let file = std::fs::File::open(&path).expect("the file");
    let began = std::time::Instant::now();
    let mut g = Gunzip::new(file, u64::MAX);
    let (mut crc, mut len) = (0, 0);
    loop {
        let piece = g.fill_buf().expect("whole");
        if piece.is_empty() {
            break;
        }
        let n = piece.len();
        crc = crc32(crc, piece);
        len += n;
        g.consume(n);
    }
    eprintln!("{path}: {len} bytes, crc {crc:08x}, {:?}", began.elapsed());
}
