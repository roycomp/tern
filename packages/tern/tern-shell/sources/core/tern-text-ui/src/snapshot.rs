// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Frames for people and for tests, on this machine: a frame composited over a backdrop
//! written as a PNG (RGB, deflate with fixed Huffman codes and run-length matches, written
//! here: a few dozen lines instead of an image crate), and a small luma signature that
//! reference tests compare.

use std::io::{self, Write};
use std::path::Path;

/// A drawn frame: premultiplied ARGB8888 pixels, as a canvas left them.
pub struct Frame<'a> {
    pub px: &'a [u8],
    pub width: u32,
    pub height: u32,
    pub stride: usize,
}

impl Frame<'_> {
    /// The pixel's (r, g, b, a), premultiplied; zero outside.
    fn argb(&self, x: u32, y: u32) -> [u8; 4] {
        let i = y as usize * self.stride + x as usize * 4;
        match self.px.get(i..i + 4) {
            Some(p) => [p[2], p[1], p[0], p[3]],
            None => [0; 4],
        }
    }

    /// The frame over `backdrop(x, y)` (an RGB colour), as the display plane would blend
    /// it over the video: out = src + dst × (1 − α).
    pub fn composite(&self, backdrop: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.width as usize * self.height as usize * 3);
        for y in 0..self.height {
            for x in 0..self.width {
                let [r, g, b, a] = self.argb(x, y);
                let d = backdrop(x, y);
                let inv = 255 - a as u32;
                for (s, d) in [r, g, b].into_iter().zip(d) {
                    out.push((s as u32 + (d as u32 * inv + 127) / 255).min(255) as u8);
                }
            }
        }
        out
    }
}

/// A stand-in for the video under the playback overlay: a soft diagonal gradient with
/// a few bands, so the overlay's translucency can be seen.
pub fn video_backdrop(width: u32, height: u32) -> impl Fn(u32, u32) -> [u8; 3] {
    move |x, y| {
        let t = (x as f32 / width.max(1) as f32) * 0.6 + (y as f32 / height.max(1) as f32) * 0.4;
        let band = ((x * 8 / width.max(1)) % 2) as f32 * 0.08;
        let v = (40.0 + 150.0 * (t + band)).clamp(0.0, 255.0) as u8;
        [v, (v as f32 * 0.85) as u8, (v as f32 * 0.7) as u8]
    }
}

/// Black: what is behind the UI plane when nothing plays.
pub fn black(_: u32, _: u32) -> [u8; 3] {
    [0, 0, 0]
}

/// Writes RGB rows (`width × height × 3` bytes) as a PNG file.
pub fn write_png(path: &Path, rgb: &[u8], width: u32, height: u32) -> io::Result<()> {
    if rgb.len() != width as usize * height as usize * 3 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "RGB data doesn't match the size",
        ));
    }
    let png = encode_png(rgb, width, height);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut file = std::fs::File::create(path)?;
    file.write_all(&png)?;
    file.flush()
}

/// The PNG bytes for RGB rows.
pub fn encode_png(rgb: &[u8], width: u32, height: u32) -> Vec<u8> {
    let row = width as usize * 3;
    // filter each row with "Up" (2): the UI is mostly flat areas and repeats down the
    // screen, so most bytes become zero runs
    let mut raw = Vec::with_capacity((row + 1) * height as usize);
    for y in 0..height as usize {
        let cur = &rgb[y * row..(y + 1) * row];
        raw.push(2u8);
        if y == 0 {
            raw.extend_from_slice(cur);
        } else {
            let prev = &rgb[(y - 1) * row..y * row];
            raw.extend(cur.iter().zip(prev).map(|(c, p)| c.wrapping_sub(*p)));
        }
    }
    let mut out = Vec::new();
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8 bits, RGB, deflate, filters, no interlace
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &zlib(&raw));
    chunk(&mut out, b"IEND", &[]);
    out
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

pub fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

/// Writes bits least significant first, as deflate packs them.
struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        self.acc |= (value as u64) << self.n;
        self.n += count;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }

    /// A Huffman code, which deflate packs most significant bit first.
    fn code(&mut self, code: u32, len: u32) {
        let mut rev = 0;
        for i in 0..len {
            rev |= ((code >> i) & 1) << (len - 1 - i);
        }
        self.put(rev, len);
    }

    fn finish(mut self) -> Vec<u8> {
        if self.n > 0 {
            self.out.push(self.acc as u8);
        }
        self.out
    }
}

/// A literal or length symbol in the fixed Huffman code (RFC 1951, 3.2.6).
fn fixed_literal(bits: &mut Bits, sym: u32) {
    match sym {
        0..=143 => bits.code(0x30 + sym, 8),
        144..=255 => bits.code(0x190 + sym - 144, 9),
        256..=279 => bits.code(sym - 256, 7),
        _ => bits.code(0xc0 + sym - 280, 8),
    }
}

const LENGTH_BASE: [u32; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];

/// A match of `len` (3 to 258) bytes at distance 1 (the byte before, repeated).
fn run(bits: &mut Bits, len: u32) {
    let i = LENGTH_BASE.iter().rposition(|&b| b <= len).unwrap_or(0);
    fixed_literal(bits, 257 + i as u32);
    bits.put(len - LENGTH_BASE[i], LENGTH_EXTRA[i]);
    bits.code(0, 5); // distance code 0: distance 1
}

/// zlib around one fixed-Huffman deflate block with runs of repeated bytes as matches.
pub fn zlib(data: &[u8]) -> Vec<u8> {
    let mut bits = Bits {
        out: vec![0x78, 0x01],
        acc: 0,
        n: 0,
    };
    bits.put(1, 1); // the last block
    bits.put(1, 2); // fixed Huffman codes
    let mut i = 0;
    while i < data.len() {
        let b = data[i];
        fixed_literal(&mut bits, b as u32);
        i += 1;
        let mut same = 0;
        while i + same < data.len() && data[i + same] == b && same < 258 {
            same += 1;
        }
        if same >= 3 {
            run(&mut bits, same as u32);
            i += same;
        }
    }
    fixed_literal(&mut bits, 256);
    let mut out = bits.finish();
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

/// The frame's luma averaged over a `cols × rows` grid, one hex byte per cell, a line per
/// row: small enough to keep in a test as the reference image, coarse enough not to change
/// with a pixel's rounding.
pub fn signature(rgb: &[u8], width: u32, height: u32, cols: u32, rows: u32) -> String {
    let mut out = String::new();
    for gy in 0..rows {
        let (y0, y1) = (gy * height / rows, (gy + 1) * height / rows);
        for gx in 0..cols {
            let (x0, x1) = (gx * width / cols, (gx + 1) * width / cols);
            let mut sum = 0u64;
            let mut count = 0u64;
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = (y as usize * width as usize + x as usize) * 3;
                    if let Some(p) = rgb.get(i..i + 3) {
                        sum +=
                            (p[0] as u64 * 2126 + p[1] as u64 * 7152 + p[2] as u64 * 722) / 10000;
                        count += 1;
                    }
                }
            }
            let v = sum.checked_div(count).unwrap_or(0);
            out.push_str(&format!("{v:02x}"));
        }
        out.push('\n');
    }
    out
}

/// The largest difference between two signatures' cells, or None when their shapes differ.
pub fn signature_distance(a: &str, b: &str) -> Option<u8> {
    let (la, lb): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    if la.len() != lb.len() {
        return None;
    }
    let mut worst = 0u8;
    for (ra, rb) in la.iter().zip(&lb) {
        if ra.len() != rb.len() || ra.len() % 2 != 0 {
            return None;
        }
        for i in (0..ra.len()).step_by(2) {
            let va = u8::from_str_radix(ra.get(i..i + 2)?, 16).ok()?;
            let vb = u8::from_str_radix(rb.get(i..i + 2)?, 16).ok()?;
            worst = worst.max(va.abs_diff(vb));
        }
    }
    Some(worst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums() {
        assert_eq!(crc32(b"IEND"), 0xae42_6082);
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);
    }

    /// Inflates a fixed-Huffman block the way `zlib` writes it, to check the encoder
    /// without a decoder crate.
    fn inflate_fixed(z: &[u8]) -> Vec<u8> {
        let data = &z[2..z.len() - 4];
        let mut pos = 0usize;
        let mut bit = |n: u32| -> u32 {
            let mut v = 0;
            for i in 0..n {
                let byte = data[pos / 8];
                v |= (((byte >> (pos % 8)) & 1) as u32) << i;
                pos += 1;
            }
            v
        };
        assert_eq!(bit(1), 1);
        assert_eq!(bit(2), 1);
        let mut out: Vec<u8> = Vec::new();
        loop {
            // read a fixed code: 7 bits first, then up to 9, most significant first
            let mut code = 0u32;
            let mut len = 0;
            let sym = loop {
                code = (code << 1) | bit(1);
                len += 1;
                match len {
                    7 if code <= 0x17 => break code + 256,
                    8 if (0x30..=0xbf).contains(&code) => break code - 0x30,
                    8 if (0xc0..=0xc7).contains(&code) => break code - 0xc0 + 280,
                    9 if (0x190..=0x1ff).contains(&code) => break code - 0x190 + 144,
                    _ => {}
                }
            };
            match sym {
                0..=255 => out.push(sym as u8),
                256 => break,
                _ => {
                    let i = (sym - 257) as usize;
                    let len = LENGTH_BASE[i] + bit(LENGTH_EXTRA[i]);
                    let mut dist = 0;
                    for _ in 0..5 {
                        dist = (dist << 1) | bit(1);
                    }
                    assert_eq!(dist, 0);
                    for _ in 0..len {
                        let last = *out.last().expect("a byte to repeat");
                        out.push(last);
                    }
                }
            }
        }
        out
    }

    #[test]
    fn deflate_round_trips() {
        let mut data = Vec::new();
        data.extend_from_slice(b"abc");
        data.extend(std::iter::repeat_n(0u8, 1000));
        data.extend((0..=255u8).cycle().take(600));
        data.extend(std::iter::repeat_n(7u8, 4));
        data.extend(std::iter::repeat_n(9u8, 259));
        let z = zlib(&data);
        assert_eq!(&z[..2], &[0x78, 0x01]);
        assert_eq!((z[0] as u16 * 256 + z[1] as u16) % 31, 0);
        assert_eq!(inflate_fixed(&z), data);
        assert_eq!(&z[z.len() - 4..], &adler32(&data).to_be_bytes());
    }

    #[test]
    fn png_structure() {
        let rgb = vec![10u8; 4 * 3 * 3];
        let png = encode_png(&rgb, 4, 3);
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(&png[16..20], &4u32.to_be_bytes());
        assert_eq!(&png[20..24], &3u32.to_be_bytes());
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
    }

    #[test]
    fn compositing_premultiplied_over_a_backdrop() {
        // half-transparent black over white: grey 128 (rounded)
        let px = [0u8, 0, 0, 128];
        let frame = Frame {
            px: &px,
            width: 1,
            height: 1,
            stride: 4,
        };
        assert_eq!(frame.composite(|_, _| [255, 255, 255]), vec![127, 127, 127]);
        // opaque pixels hide the backdrop
        let px = [0x30u8, 0x20, 0x10, 255];
        let frame = Frame {
            px: &px,
            width: 1,
            height: 1,
            stride: 4,
        };
        assert_eq!(
            frame.composite(|_, _| [255, 255, 255]),
            vec![0x10, 0x20, 0x30]
        );
    }

    #[test]
    fn signatures() {
        let rgb: Vec<u8> = (0..4 * 2)
            .flat_map(|i| if i % 4 < 2 { [0u8; 3] } else { [255u8; 3] })
            .collect();
        let s = signature(&rgb, 4, 2, 2, 1);
        assert_eq!(s, "00ff\n");
        assert_eq!(signature_distance("00ff\n", "01fe\n"), Some(1));
        assert_eq!(signature_distance("00ff\n", "00ff\n00ff\n"), None);
    }
}
