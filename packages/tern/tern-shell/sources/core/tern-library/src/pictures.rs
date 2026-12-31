// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The picture cache on the box ([`DEFAULT_DIR`], a parameter), and pictures decoded for a
//! UI (docs/decisions/0013-the-library.md, section 5).
//!
//! - **Files** are named by a hash of the picture's TMDB path and size ([`file_name`]: FNV-1a,
//!   64 bits, in hex, under a folder of its first two digits), written through
//!   `tern_core::store::save_bytes` (the box's own storage only; refused under the shares),
//!   removed through `tern_core::store::remove`, read through the core's read-only opener
//!   (`tern_core::readonly::MediaFile`), at most [`MAX_FILE`].
//! - **The format** is read from the first bytes ([`sniff`]: JPEG, PNG, WebP), never from a
//!   name: TMDB's picture host may answer WebP for a `.jpg`. Anything else isn't kept.
//! - **Decoding** is a [`Decoder`]'s (FFmpeg on the Pi: `crate::ff`), to straight RGBA at a
//!   size that fits the one asked ([`fit`]); [`premultiply`] makes it what a UI gets.

use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

/// Where the program keeps the pictures: the box's cache folder, on its own card.
pub const DEFAULT_DIR: &str = "/storage/.cache/tern-shell/pictures";
/// A picture's file is at most this large (fetched or read).
pub const MAX_FILE: usize = 24 << 20;
/// The largest picture decoded, in pixels each way.
pub const MAX_SIDE: u32 = 8192;

/// A picture's format, by its first bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    Jpeg,
    Png,
    Webp,
}

/// The format `bytes` start as; none for anything else.
pub fn sniff(bytes: &[u8]) -> Option<Format> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(Format::Jpeg)
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some(Format::Png)
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(Format::Webp)
    } else {
        None
    }
}

/// FNV-1a, 64 bits.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The cache's file for TMDB's `path` at `size`: `ab/ab…` (16 hex digits).
pub fn file_name(size: &str, path: &str) -> String {
    let h = format!("{:016x}", fnv1a(format!("{size}{path}").as_bytes()));
    format!("{}/{h}", &h[..2])
}

/// Whether `name` is one [`file_name`] makes (nothing else is read or removed).
fn valid_name(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 19
        && b[2] == b'/'
        && b[..2] == b[3..5]
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 2 || c.is_ascii_hexdigit())
}

/// The cache's folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cache {
    pub dir: PathBuf,
}

fn bad_name() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "not a picture cache name")
}

impl Cache {
    pub fn new(dir: impl Into<PathBuf>) -> Cache {
        Cache { dir: dir.into() }
    }

    fn path(&self, name: &str) -> io::Result<PathBuf> {
        if !valid_name(name) {
            return Err(bad_name());
        }
        Ok(self.dir.join(name))
    }

    /// Keeps `bytes` as `name` (its folders made); refused under the shares.
    pub fn save(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        tern_core::store::save_bytes(&self.path(name)?, bytes)
    }

    /// The file `name`, at most [`MAX_FILE`], through the core's read-only opener (a
    /// regular file only).
    pub fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        let file = tern_core::readonly::MediaFile::open(&self.path(name)?)?;
        let mut out = Vec::new();
        file.take(MAX_FILE as u64 + 1).read_to_end(&mut out)?;
        if out.len() > MAX_FILE {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "too large"));
        }
        Ok(out)
    }

    /// Reads the file `name` through (at most [`MAX_FILE`]) into `buf` again and again, only
    /// for the kernel to have it in memory, asking `go_on` before each read; the bytes read,
    /// none if told to stop.
    pub fn read_through(
        &self,
        name: &str,
        buf: &mut [u8],
        go_on: &mut dyn FnMut() -> bool,
    ) -> io::Result<Option<u64>> {
        let mut file = tern_core::readonly::MediaFile::open(&self.path(name)?)?;
        let mut done: u64 = 0;
        while done < MAX_FILE as u64 {
            if !go_on() {
                return Ok(None);
            }
            match file.read(buf) {
                Ok(0) => break,
                Ok(n) => done += n as u64,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(Some(done))
    }

    /// The size of the file `name` and when it was written (s since the epoch): a regular
    /// file only.
    pub fn stat(&self, name: &str) -> io::Result<(u64, i64)> {
        let m = tern_core::readonly::metadata(&self.path(name)?)?;
        if !m.is_file() {
            return Err(bad_name());
        }
        Ok((m.len(), m.mtime()))
    }

    /// Drops the file `name` (gone already: no error).
    pub fn remove(&self, name: &str) -> io::Result<()> {
        tern_core::store::remove(&self.path(name)?)
    }

    /// Removes every file of the cache's folder [`file_name`] makes (`ab/ab…`) that `keep`
    /// doesn't keep, listed through the core's read-only lister; nothing else is touched
    /// (another name, a link, a folder). Returns how many went; a folder that can't be listed
    /// is an error (none yet: nothing to remove).
    pub fn sweep(&self, mut keep: impl FnMut(&str) -> bool) -> io::Result<usize> {
        let top = match tern_core::readonly::read_dir(&self.dir) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e),
        };
        let mut gone = 0;
        for sub in top.flatten() {
            let Some(sub_name) = sub.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if sub_name.len() != 2
                || !sub_name.bytes().all(|b| b.is_ascii_hexdigit())
                || !sub.file_type().is_ok_and(|t| t.is_dir())
            {
                continue;
            }
            let Ok(files) = tern_core::readonly::read_dir(&sub.path()) else {
                continue;
            };
            for f in files.flatten() {
                let Some(name) = f.file_name().to_str().map(|n| format!("{sub_name}/{n}")) else {
                    continue;
                };
                if !valid_name(&name) || !f.file_type().is_ok_and(|t| t.is_file()) || keep(&name) {
                    continue;
                }
                self.remove(&name)?;
                gone += 1;
            }
        }
        Ok(gone)
    }

    /// Whether the cache's folder may be written: not under the shares.
    pub fn writable(&self) -> bool {
        tern_core::store::writable_path(&self.dir)
    }
}

/// A picture decoded: `width` by `height`, RGBA rows packed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Decodes a picture to fit `max_w` by `max_h` (0: no limit), never larger than it is, to
/// straight (not premultiplied) RGBA.
pub trait Decoder: Send {
    fn decode(
        &mut self,
        bytes: &[u8],
        format: Format,
        max_w: u32,
        max_h: u32,
    ) -> Result<Rgba, String>;
}

/// A build without FFmpeg: nothing decodes.
pub struct NoDecoder;

impl Decoder for NoDecoder {
    fn decode(&mut self, _: &[u8], _: Format, _: u32, _: u32) -> Result<Rgba, String> {
        Err("this build has no FFmpeg: pictures aren't decoded".into())
    }
}

/// The box's decoder: FFmpeg's; none in a build without FFmpeg (this machine's).
pub fn box_decoder() -> Box<dyn Decoder> {
    #[cfg(tern_hw)]
    {
        Box::new(crate::ff::Pictures)
    }
    #[cfg(not(tern_hw))]
    {
        Box::new(NoDecoder)
    }
}

/// `w` by `h` scaled to fit `max_w` by `max_h` (0: no limit that way), its aspect kept,
/// never larger, at least 1 by 1.
pub fn fit(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let (w, h) = (w.max(1), h.max(1));
    let mw = if max_w == 0 { w } else { max_w.min(w) };
    let mh = if max_h == 0 { h } else { max_h.min(h) };
    let (sw, sh) = if u64::from(mw) * u64::from(h) <= u64::from(mh) * u64::from(w) {
        (mw, u64::from(h) * u64::from(mw) / u64::from(w))
    } else {
        (
            u32::try_from(u64::from(w) * u64::from(mh) / u64::from(h)).unwrap_or(mw),
            u64::from(mh),
        )
    };
    (sw.max(1), u32::try_from(sh).unwrap_or(mh).max(1))
}

/// Each pixel's colour multiplied by its alpha (rounded), in place.
pub fn premultiply(rgba: &mut [u8]) {
    for p in rgba.as_chunks_mut::<4>().0 {
        let a = u16::from(p[3]);
        if a == 255 {
            continue;
        }
        for c in &mut p[..3] {
            *c = ((u16::from(*c) * a + 127) / 255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_by_their_first_bytes() {
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0]), Some(Format::Jpeg));
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"), Some(Format::Png));
        assert_eq!(sniff(b"RIFF\x10\0\0\0WEBPVP8 "), Some(Format::Webp));
        assert_eq!(sniff(b"RIFF\x10\0\0\0WAVEfmt "), None);
        assert_eq!(sniff(b"<html>"), None);
        assert_eq!(sniff(b""), None);
        assert_eq!(sniff(b"RIFF"), None);
    }

    #[test]
    fn names_are_hashes_in_two_levels() {
        let n = file_name("w342", "/abc123.jpg");
        assert_eq!(n.len(), 19);
        assert!(valid_name(&n), "{n}");
        assert_eq!(n, file_name("w342", "/abc123.jpg"));
        assert_ne!(n, file_name("w500", "/abc123.jpg"));
        for bad in [
            "../etc/passwd",
            "ab/cd",
            "zz/zz00000000000000",
            "ab/cd00000000000000",
        ] {
            assert!(!valid_name(bad), "{bad}");
        }
        let c = Cache::new("/storage/.cache/tern-shell/pictures");
        assert!(c.read("../../x").is_err());
        assert!(c.writable());
        assert!(!Cache::new("/storage/network/x").writable());
        assert!(Cache::new("/storage/network/x").save(&n, b"x").is_err());
    }

    #[test]
    fn the_cache_keeps_reads_and_drops_files() {
        let dir = std::env::temp_dir().join(format!("tern-pictures-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let real = std::fs::canonicalize(std::env::temp_dir()).expect("temp");
        let c = Cache::new(real.join(dir.file_name().expect("a name")));
        let n = file_name("w300", "/s.jpg");
        c.save(&n, &[0xFF, 0xD8, 0xFF, 1]).expect("saved");
        assert_eq!(c.read(&n).ok(), Some(vec![0xFF, 0xD8, 0xFF, 1]));
        assert!(c.stat(&n).is_ok_and(|(size, at)| size == 4 && at > 0));
        let mut buf = [0; 3];
        let mut asked = 0;
        let mut go = |most: u32| {
            asked += 1;
            asked <= most
        };
        let read = c.read_through(&n, &mut buf, &mut || go(9)).expect("read");
        assert_eq!(read, Some(4), "in two reads, and the end");
        assert_eq!(asked, 3);
        assert!(matches!(
            c.read_through(&n, &mut buf, &mut || false),
            Ok(None)
        ));
        assert!(c.read_through("../../x", &mut buf, &mut || true).is_err());
        c.remove(&n).expect("removed");
        assert!(c.read(&n).is_err() && c.stat(&n).is_err());
        c.remove(&n).expect("gone: no error");
        let _ = std::fs::remove_dir_all(&c.dir);
    }

    /// A sweep removes the cache's own files only (by their names' shape), those `keep`
    /// keeps stay, and nothing beside the folder or of another shape is touched.
    #[test]
    fn a_sweep_removes_the_cache_s_files_only() {
        let real = std::fs::canonicalize(std::env::temp_dir()).expect("temp");
        let root = real.join(format!("tern-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let c = Cache::new(root.join("pictures"));
        assert_eq!(c.sweep(|_| false).ok(), Some(0), "no folder yet");
        let (a, b) = (file_name("w342", "/a.jpg"), file_name("w342", "/b.jpg"));
        c.save(&a, b"\xFF\xD8\xFF").expect("saved");
        c.save(&b, b"\xFF\xD8\xFF").expect("saved");
        let beside = root.join("beside.jpg");
        std::fs::write(&beside, b"x").expect("beside");
        std::fs::write(c.dir.join("notes.txt"), b"x").expect("other");
        let odd = c.dir.join(&a[..2]).join("not-a-hash");
        std::fs::write(&odd, b"x").expect("odd");
        assert_eq!(c.sweep(|n| n == b).ok(), Some(1));
        assert!(c.read(&a).is_err() && c.read(&b).is_ok());
        assert!(beside.exists() && odd.exists() && c.dir.join("notes.txt").exists());
        assert_eq!(c.sweep(|_| false).ok(), Some(1));
        assert_eq!(c.sweep(|_| false).ok(), Some(0), "again: nothing left");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn sizes_fit_and_alpha_is_premultiplied() {
        assert_eq!(fit(342, 513, 200, 200), (133, 200));
        assert_eq!(fit(1280, 720, 640, 0), (640, 360));
        assert_eq!(fit(500, 150, 0, 0), (500, 150));
        assert_eq!(fit(500, 150, 1000, 1000), (500, 150), "never enlarged");
        assert_eq!(fit(1, 10_000, 10, 1), (1, 1));
        assert_eq!(fit(0, 0, 5, 5), (1, 1));
        let mut px = vec![200, 100, 50, 255, 200, 100, 50, 128, 255, 255, 255, 0];
        premultiply(&mut px);
        assert_eq!(px, vec![200, 100, 50, 255, 100, 50, 25, 128, 0, 0, 0, 0]);
    }
}
