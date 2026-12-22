// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use std::io::Cursor;

use super::*;

const IDX: &str = "\u{feff}# VobSub index file, v7 (do not modify this line!)\r\n\
size: 720x576\r\n\
org: 0, 0\r\n\
palette: 000000, 828282, ffffff, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0\r\n\
# Language index in use\r\n\
langidx: 0\r\n\
\r\n\
# English\r\n\
id: en, index: 0\r\n\
alt: English\r\n\
timestamp: 00:00:08:708, filepos: 000001000\r\n\
timestamp: 00:00:01:101, filepos: 000000000\r\n\
id: de, index: 3\r\n\
delay: -00:00:01:000\r\n\
timestamp: 00:01:01:000, filepos: 0000a8000\r\n\
timestamp: 00:00:00:500, filepos: 0000a9000\r\n\
id: fr, index: 4\r\n";

#[test]
fn an_index_gives_its_header_and_each_language_s_pictures() {
    let idx = parse(IDX.as_bytes());
    assert!(
        idx.header
            .starts_with("size: 720x576\norg: 0, 0\npalette: 000000, 828282")
    );
    assert!(!idx.header.contains('#') && !idx.header.contains("id:"));
    let l = &idx.languages;
    assert_eq!(l.len(), 2, "French has no picture: {l:?}");
    assert_eq!((l[0].id.as_str(), l[0].name.as_str()), ("en", "English"));
    assert_eq!(l[0].stream, 0);
    assert_eq!(l[0].cues, [(1_101_000, 0), (8_708_000, 0x1000)], "by time");
    assert_eq!((l[1].id.as_str(), l[1].stream), ("de", 3));
    // moved a second back; one that would start before the film is left out
    assert_eq!(l[1].cues, [(60_000_000, 0xa8000)]);
}

#[test]
fn lines_that_are_not_an_index_s_are_passed_over() {
    for text in [
        "",
        "timestamp: 00:00:01:000, filepos: 0",
        "id: en, index: 99\ntimestamp: 00:00:01:000, filepos: 0",
        "id: en, index: -1\ntimestamp: 00:00:01:000, filepos: 0",
        "id: en, index: 0\ntimestamp: 00:00:01, filepos: 0",
        "id: en, index: 0\ntimestamp: 00:00:01:000",
        "id: en, index: 0\ntimestamp: 00:00:01:000, filepos: xyz",
        "id: en, index: 0\ntimestamp: 99999999999:00:01:000, filepos: 0",
        "id: en, index: 0\ntimestamp: 00:00:01:000, filepos: fffffffffffffffff",
    ] {
        assert_eq!(parse(text.as_bytes()).languages, [], "{text}");
    }
    // without a number: the first stream; the same stream twice: one language
    let l = parse(b"id: en\ntimestamp: 0:0:1:0, filepos: 0\nid: xx, index: 0\ntimestamp: 0:0:2:0, filepos: 8\n");
    assert_eq!(l.languages.len(), 1);
    assert_eq!(l.languages[0].cues.len(), 2);
    // bounded, whatever it holds
    let long = format!("{}id: en, index: 0\n", "x: y\n".repeat(100_000));
    assert!(parse(long.as_bytes()).header.len() <= MAX_HEADER);
    let many = format!(
        "id: en, index: 0\n{}",
        "timestamp: 0:0:1:0, filepos: 0\n".repeat(30_000)
    );
    assert_eq!(parse(many.as_bytes()).languages[0].cues.len(), MAX_CUES);
    parse(&(0..=255u8).cycle().take(100_000).collect::<Vec<u8>>());
}

/// Hours up to what 32 bits hold, in a time and in a delay: left out, not wrapped.
#[test]
fn times_past_any_film_s_length_are_left_out() {
    let cues = |lines: &str| {
        let idx = parse(format!("id: en, index: 0\n{lines}").as_bytes());
        let l = idx.languages.into_iter().next();
        l.map_or(Vec::new(), |l| l.cues)
    };
    let at = |t: &str| format!("timestamp: {t}, filepos: 0\n");
    for t in [
        "4294967295:4294967295:4294967295:4294967295",
        "4294967295:00:00:000",
        "2562047789:00:00:000",
        "48:00:00:001",
        "00:4294967295:00:000",
    ] {
        assert_eq!(cues(&at(t)), [], "{t}");
        // as a delay it moves nothing
        for sign in ["", "+", "-"] {
            let moved = format!("delay: {sign}{t}\n{}", at("00:00:01:000"));
            assert_eq!(cues(&moved), [(1_000_000, 0)], "{sign}{t}");
        }
    }
    assert_eq!(cues(&at("48:00:00:000")), [(MAX_TIME_US, 0)]);
    let late = format!("delay: 47:00:00:000\n{}", at("01:00:00:001"));
    assert_eq!(cues(&late), [], "past it with the delay");
}

/// A pack and in it a packet of the private stream with `data` for the subtitle stream
/// `stream`, padded to the 2048 bytes of a disc's sector.
fn sector(stream: u8, data: &[u8]) -> Vec<u8> {
    // MPEG-2's pack header, no stuffing
    let mut out = vec![0, 0, 1, 0xBA, 0x44, 0, 4, 0, 4, 1, 1, 0x89, 0xC3, 0xF8];
    let pes = |code: u8, body: &[u8]| {
        let mut p = vec![0, 0, 1, code, (body.len() >> 8) as u8, body.len() as u8];
        p.extend(body);
        p
    };
    // flags, a header of 5 bytes (a time), the stream
    let mut body = vec![0x81, 0x80, 5, 0x21, 0, 1, 0, 1, 0x20 | stream];
    body.extend(data);
    out.extend(pes(0xBD, &body));
    let left = 2048 - out.len();
    if left >= 6 {
        out.extend(pes(0xBE, &vec![0xff; left - 6]));
    }
    out
}

/// A picture's bytes: its size, then `fill`.
fn picture(size: u16, fill: u8) -> Vec<u8> {
    let mut p = vec![fill; usize::from(size)];
    p[..2].copy_from_slice(&size.to_be_bytes());
    p
}

fn language(stream: u8, cues: &[(i64, u64)]) -> Language {
    Language {
        stream,
        cues: cues.to_vec(),
        ..Language::default()
    }
}

#[test]
fn a_picture_is_put_together_from_its_packets() {
    let (small, large) = (picture(100, 1), picture(5000, 2));
    // sectors: the small one; the large one in three, another language's between them
    let sub = [
        sector(0, &small),
        sector(0, &large[..2000]),
        sector(3, &picture(50, 9)),
        sector(0, &large[2000..4000]),
        sector(0, &large[4000..]),
    ]
    .concat();
    let cues = [
        (1_000, 0),
        (2_000, 2048),
        (3_000, 5 * 2048),
        (4_000, 1 << 40),
    ];
    let mut p = Pictures::new(Cursor::new(&sub), language(0, &cues));
    assert_eq!(p.read().unwrap(), Some((1_000, small.clone())));
    assert_eq!(p.read().unwrap(), Some((2_000, large.clone())));
    // the last two places are at the end and past it
    assert_eq!(p.read().unwrap(), None);
    assert_eq!(p.missing, 2);
    // a seek: the picture that started last, before the target
    for (at, start) in [(0, 1_000), (1_000, 1_000), (1_999, 1_000), (2_500, 2_000)] {
        p.seek(at);
        assert_eq!(p.read().unwrap().map(|(t, _)| t), Some(start), "{at}");
    }
    let mut other = Pictures::new(Cursor::new(&sub), language(3, &[(5, 4096)]));
    assert_eq!(other.read().unwrap(), Some((5, picture(50, 9))));
}

/// A `.sub` that counts the places it is read at.
struct Counted {
    sub: Cursor<Vec<u8>>,
    seeks: usize,
}

impl Read for Counted {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.sub.read(buf)
    }
}

impl Seek for Counted {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.seeks += 1;
        self.sub.seek(to)
    }
}

/// A pair whose places are all wrong costs a few reads a call and a bounded number in all,
/// however often it is asked: the thread that reads the film is the one that waits.
#[test]
fn missing_pictures_are_passed_over_a_few_at_a_time_and_then_no_more() {
    let sub = Counted {
        sub: Cursor::new(vec![0xAA; 1 << 16]),
        seeks: 0,
    };
    let cues: Vec<(i64, u64)> = (0..MAX_CUES as i64).map(|i| (i, 0)).collect();
    let mut p = Pictures::new(sub, language(0, &cues));
    assert!(p.read().is_err());
    assert_eq!(p.sub.seeks, MISSING_IN_A_ROW);
    for i in 0..1_000 {
        p.seek(i * 20);
        let before = p.sub.seeks;
        assert!(p.read().is_err());
        assert!(p.sub.seeks - before <= MISSING_IN_A_ROW);
    }
    assert_eq!(p.sub.seeks as u64, MAX_MISSING);
    assert_eq!(p.missing, MAX_MISSING);
}

/// A gap in a pair that is otherwise good: each missing picture is looked for once, and what
/// comes after the gap is still read.
#[test]
fn a_damaged_part_of_a_pair_does_not_end_it() {
    let good = picture(100, 1);
    let sub = Counted {
        sub: Cursor::new([sector(0, &good), vec![0xAA; 2048]].concat()),
        seeks: 0,
    };
    let few = MISSING_IN_A_ROW as i64 - 1;
    let gap = few + 1 + MISSING_IN_A_ROW as i64;
    // some missing, a good one, as many missing as end a call, a good one
    let place = |i: i64| if i == few || i == gap { 0 } else { 2048 };
    let cues: Vec<(i64, u64)> = (0..=gap).map(|i| (i, place(i))).collect();
    let mut p = Pictures::new(sub, language(0, &cues));
    assert_eq!(p.read().unwrap(), Some((few, good.clone())));
    assert!(p.read().is_err());
    assert_eq!(p.read().unwrap(), Some((gap, good.clone())));
    assert_eq!(p.read().unwrap(), None);
    // back to the start: none of the missing ones is looked for again
    let before = p.sub.seeks;
    p.seek(0);
    assert_eq!(p.read().unwrap(), Some((few, good.clone())));
    assert_eq!(p.read().unwrap(), Some((gap, good)));
    assert_eq!(p.sub.seeks - before, 2);
}

#[test]
fn an_mpeg_1_pack_and_the_large_kind_read_too() {
    // MPEG-1's shorter pack header before the same packet
    let data = picture(60, 7);
    let mut old = vec![0, 0, 1, 0xBA, 0x21, 0, 1, 0, 1, 0x80, 0, 1];
    old.extend(&sector(0, &data)[14..]);
    let mut p = Pictures::new(Cursor::new(&old), language(0, &[(0, 0)]));
    assert_eq!(p.read().unwrap(), Some((0, data)));
    // a size of 0, then one of 32 bits
    let mut big = vec![5u8; 3000];
    big[..6].copy_from_slice(&[0, 0, 0, 0, 0x0B, 0xB8]);
    let sub = [sector(1, &big[..1900]), sector(1, &big[1900..])].concat();
    let mut p = Pictures::new(Cursor::new(&sub), language(1, &[(0, 0)]));
    assert_eq!(p.read().unwrap(), Some((0, big)));
}

#[test]
fn a_hostile_sub_ends_in_an_answer() {
    let good = [
        sector(0, &picture(3000, 1)[..2000]),
        sector(0, &picture(3000, 1)[2000..]),
    ]
    .concat();
    let read = |sub: &[u8]| {
        let mut p = Pictures::new(Cursor::new(sub), language(0, &[(0, 0)]));
        p.read().expect("no read error")
    };
    assert!(read(&good).is_some());
    for n in 0..good.len() {
        read(&good[..n]);
    }
    // a picture that never ends: read up to the most, no more
    let mut endless = sector(0, &[0, 0, 0x00, 0x0F, 0xFF, 0xFF]);
    for _ in 0..2000 {
        endless.extend(sector(0, &[3; 1900]));
    }
    let mut r = Cursor::new(&endless);
    assert_eq!(subpicture(&mut r, 0, 0).unwrap(), None);
    assert!(r.position() <= (MAX_PICTURE_READ + (16 << 10)) as u64);
    // empty packets, one after the other
    let empty = [0, 0, 1, 0xBE, 0, 0].repeat(400_000);
    assert_eq!(read(&empty), None);
    // sizes that make no sense
    for data in [&[0, 1, 0, 0][..], &[0, 0, 0xff, 0xff, 0xff, 0xff], &[0; 40]] {
        assert_eq!(read(&sector(0, data)), None);
    }
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    for _ in 0..3_000 {
        let mut sub = good.clone();
        for _ in 0..3 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let at = (x >> 16) as usize % 64;
            sub[at] = x as u8;
        }
        read(&sub);
    }
}
