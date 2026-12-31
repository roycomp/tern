// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The settings files: the box's own store on its storage ([`STORE_PATH`]) and the image's
//! starting values ([`IMAGE_DEFAULTS_PATH`], [`KEYS_PATH`], read-only), all `key=value` text,
//! one setting a line, `#` starting a comment line. The box keeps the image's values in its
//! store at its first start with them (`prefs::Prefs::tidy`), so an update changes only what the
//! image is, never what the box is set to.
//!
//! [`Store`] keeps every line it understood in order, comments among them; which lines this
//! version reads, and what happens to the others, is `prefs`' (`prefs::known`). A line it doesn't
//! understand (no `=`, a key with other characters than letters, digits and `._@-`, a value
//! with control characters, text that isn't UTF-8) is skipped, and the whole file gets one
//! warning that counts them. [`load`] reads a regular file only, never through a symbolic
//! link (`O_NOFOLLOW`, then `fstat`), and at most [`MAX_BYTES`] and one byte of it: a larger
//! file, a FIFO or a device is not read at all. Either way the program carries on with what
//! it has (the defaults at worst), and the next save writes a clean file.
//!
//! [`save`] is the program's one writer of settings (docs/decisions/0010-settings-store-and-
//! auto.md): a temporary file next to the store, written and flushed to the card (`fsync`),
//! then renamed over the store and the directory flushed, so a power cut leaves the old file
//! or the new one, never half of one. Tern never writes to a network share, and the store's
//! path is a constant, not a setting. `save`:
//! - refuses a relative path, `.` or `..` in it, or anything under `/storage/network` (where
//!   the shares are mounted), by the path's text;
//! - holds the deepest part of the store's directory that exists open (`O_DIRECTORY |
//!   O_NOFOLLOW`) and refuses it unless its real path (`canonicalize`) is the path asked for,
//!   not under the shares, and the very directory held (device and inode): no symbolic link
//!   on the way leads elsewhere, and nothing is made before that is known;
//! - makes the missing directories one at a time inside the one held, holding each in turn,
//!   and does everything else inside the last one held: a directory swapped for a link
//!   after the check changes nothing, as the descriptor, not the path, is used. Safe Rust
//!   has no `openat`, so a name inside a held directory is reached as
//!   `/proc/self/fd/<n>/<name>`: the kernel takes the descriptor's link to the directory
//!   itself and does not walk its path again (no `/proc`, no save);
//! - refuses a store that is a symbolic link or anything but a regular file (not followed,
//!   not replaced);
//! - makes the temporary file only where nothing is (`O_CREAT | O_EXCL` with `O_NOFOLLOW`),
//!   after removing a leftover one (a power cut's, or a link): a link put back in between
//!   makes the open fail rather than be followed.
//!
//!
//! [`save_with_mode`] is `save` with the file's permission bits set exactly (the media
//! sources' list and their passwords, ADR-0014): the temporary file made with them and set
//! to them (`fchmod`) before the rename. The settings hold keys: [`save_store`] writes them
//! with [`STORE_MODE`], and [`keep_private`] gives it to a file of an older Tern's.
//!
//! [`save_checked`] is `save_with_mode` for the weekly backup (ADR-0023): the temporary file is
//! read back from the card, past the kernel's cache, and renamed only once it holds what was
//! to be written. [`make_private_dir`] makes its folder, [`read_whole`] reads it.
//!
//! The write guard (`tests/no_writes.rs`) allows these calls here and nowhere else.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

/// The box's settings, on its own SD card (`/storage` is its second partition).
pub const STORE_PATH: &str = "/storage/.config/tern-shell/settings.conf";
/// The store's mode: it holds keys and passwords. Only root's programs read it.
pub const STORE_MODE: u32 = 0o600;
/// The image's defaults (a build fills it; read-only, optional): starting values.
pub const IMAGE_DEFAULTS_PATH: &str = "/usr/share/tern-shell/defaults.conf";
/// The image's library keys (`library.tmdb_key=…`, `library.mdblist_key=…`), written at
/// build time from the developer's options when set (read-only, optional): the keys' layer
/// under the store (`prefs::Prefs::with_keys`).
pub const KEYS_PATH: &str = "/usr/share/tern-shell/keys.conf";
/// Where the network shares are mounted (docs/tern-shell/architecture.md, "Read-only media"):
/// [`save`] refuses anything below it. The folder the file list browses as the shares'.
pub const NETWORK_SHARES: &str = crate::browse::NETWORK_SHARE;
/// A settings file larger than this is not read (it isn't one Tern wrote).
pub const MAX_BYTES: usize = 256 * 1024;
const MAX_KEY: usize = 128;
const MAX_VALUE: usize = 2048;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Line {
    /// A comment or a blank line, kept as it was.
    Text(String),
    Entry {
        key: String,
        value: String,
    },
}

/// A settings file's lines.
///
/// Its `Debug` shows the keys only, never a value or a comment's text: a store may hold the
/// library's keys (the user's, or the image's keys file).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Store {
    lines: Vec<Line>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let comments = self
            .lines
            .iter()
            .filter(|l| matches!(l, Line::Text(_)))
            .count();
        f.debug_struct("Store")
            .field("keys", &self.entries().map(|(k, _)| k).collect::<Vec<_>>())
            .field("comments", &comments)
            .finish_non_exhaustive()
    }
}

/// Whether `key` may name a setting: 1 to 128 of `A-Z a-z 0-9 . _ @ -`.
pub fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_KEY
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'@' | b'-'))
}

/// Whether `value` may be a setting's value: at most 2048 bytes, no control characters
/// (so no line break can sneak a second setting in).
pub fn valid_value(value: &str) -> bool {
    value.len() <= MAX_VALUE && !value.chars().any(char::is_control)
}

impl Store {
    pub fn new() -> Store {
        Store::default()
    }

    /// Parses a file's bytes. The warning (one for the whole file) says how many lines were
    /// skipped and the first one's number; it never repeats a line's text.
    pub fn parse(bytes: &[u8]) -> (Store, Option<String>) {
        if bytes.len() > MAX_BYTES {
            return (Store::new(), Some(too_large()));
        }
        let mut store = Store::new();
        // where each key's line is, so a long file reads in one pass (set() scans)
        let mut at: HashMap<String, usize> = HashMap::new();
        let mut bad = 0usize;
        let mut first_bad = 0usize;
        let mut text = bytes;
        // a final newline ends the last line rather than starting an empty one
        if let Some(rest) = text.strip_suffix(b"\n") {
            text = rest;
        }
        if text.is_empty() {
            return (store, None);
        }
        for (n, raw) in text.split(|&b| b == b'\n').enumerate() {
            let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
            let parsed = std::str::from_utf8(raw).ok().and_then(parse_line);
            match parsed {
                Some(Line::Entry { key, value }) => match at.get(&key) {
                    // the last of a repeated key wins, in the first one's place
                    Some(&i) => store.lines[i] = Line::Entry { key, value },
                    None => {
                        at.insert(key.clone(), store.lines.len());
                        store.lines.push(Line::Entry { key, value });
                    }
                },
                Some(text) => store.lines.push(text),
                None => {
                    if bad == 0 {
                        first_bad = n + 1;
                    }
                    bad += 1;
                }
            }
        }
        let warning = (bad > 0).then(|| {
            format!(
                "skipped {bad} line(s) that aren't key=value settings (the first is line {first_bad})"
            )
        });
        (store, warning)
    }

    /// The value of `key`, if set.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.lines.iter().find_map(|l| match l {
            Line::Entry { key: k, value } if k == key => Some(value.as_str()),
            _ => None,
        })
    }

    /// Sets `key` to `value` in its place, or at the end. Returns whether anything changed.
    /// A key or value that couldn't be read back ([`valid_key`], [`valid_value`]) is not
    /// set.
    pub fn set(&mut self, key: &str, value: &str) -> bool {
        if !valid_key(key) || !valid_value(value) {
            return false;
        }
        let value = value.trim();
        for line in &mut self.lines {
            if let Line::Entry { key: k, value: v } = line
                && k == key
            {
                if v == value {
                    return false;
                }
                *v = value.to_string();
                return true;
            }
        }
        self.lines.push(Line::Entry {
            key: key.to_string(),
            value: value.to_string(),
        });
        true
    }

    /// Removes `key`. Returns whether it was there.
    pub fn remove(&mut self, key: &str) -> bool {
        let before = self.lines.len();
        self.lines
            .retain(|l| !matches!(l, Line::Entry { key: k, .. } if k == key));
        self.lines.len() != before
    }

    /// The settings in file order.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.lines.iter().filter_map(|l| match l {
            Line::Entry { key, value } => Some((key.as_str(), value.as_str())),
            Line::Text(_) => None,
        })
    }

    /// The keys that start with `prefix`.
    pub fn keys_with_prefix<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = &'a str> {
        self.entries()
            .map(|(k, _)| k)
            .filter(move |k| k.starts_with(prefix))
    }

    /// The file's text: its comments and settings in order, one a line. A store with no
    /// comment of its own starts with one saying what the file is.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        if !self.lines.iter().any(|l| matches!(l, Line::Text(_))) {
            out.push_str(
                "# Tern's settings, written by tern-shell's settings screen: key=value, one a line.\n",
            );
        }
        for line in &self.lines {
            match line {
                Line::Text(t) => out.push_str(t),
                Line::Entry { key, value } => {
                    out.push_str(key);
                    out.push('=');
                    out.push_str(value);
                }
            }
            out.push('\n');
        }
        out
    }
}

fn parse_line(line: &str) -> Option<Line> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return (!line.chars().any(|c| c.is_control() && c != '\t'))
            .then(|| Line::Text(trimmed.to_string()));
    }
    let (key, value) = trimmed.split_once('=')?;
    let (key, value) = (key.trim(), value.trim());
    (valid_key(key) && valid_value(value)).then(|| Line::Entry {
        key: key.to_string(),
        value: value.to_string(),
    })
}

fn too_large() -> String {
    format!("more than {MAX_BYTES} bytes: not read, the defaults apply")
}

/// Reads a settings file. A missing file is an empty store and no warning; a file that
/// can't be read or parsed fully is what could be parsed (maybe nothing) and a warning
/// naming the file. Only a regular file is read, not through a symbolic link, and not past
/// [`MAX_BYTES`] (one byte more tells it is too large).
pub fn load(path: &Path) -> (Store, Option<String>) {
    let refused = |why: String| {
        (
            Store::new(),
            Some(format!("{}: {why}; the defaults apply", path.display())),
        )
    };
    let file = match open_to_read(path, 0) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return (Store::new(), None),
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            return refused("a symbolic link, not read".into());
        }
        Err(e) => return refused(format!("can't read it ({e})")),
    };
    match file.metadata() {
        Ok(m) if m.is_file() => {}
        Ok(_) => return refused("not a regular file, not read".into()),
        Err(e) => return refused(format!("can't read it ({e})")),
    }
    let mut bytes = Vec::new();
    if let Err(e) = file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes) {
        return refused(format!("can't read it ({e})"));
    }
    if bytes.len() > MAX_BYTES {
        return (
            Store::new(),
            Some(format!("{}: {}", path.display(), too_large())),
        );
    }
    let (store, warning) = Store::parse(&bytes);
    (store, warning.map(|w| format!("{}: {w}", path.display())))
}

/// `path` opened to be read, with `flags` too: O_NOFOLLOW, a link is not followed (ELOOP);
/// O_NONBLOCK, a FIFO doesn't hold the open (a regular file's reads ignore it).
fn open_to_read(path: &Path, flags: libc::c_int) -> io::Result<File> {
    File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY | flags)
        .open(path)
}

/// The whole of the file `path` on the box's own storage, of `max` bytes at most: a regular
/// file only, not through a symbolic link. For a file larger than the settings may be (a
/// backup). A file that is larger, or no regular one, is `InvalidData`.
pub fn read_whole(path: &Path, max: usize) -> io::Result<Vec<u8>> {
    let file = open_to_read(path, 0)?;
    let refused = |why| Err(io::Error::new(io::ErrorKind::InvalidData, why));
    let about = file.metadata()?;
    if !about.is_file() {
        return refused("not a regular file");
    }
    let Ok(len) = usize::try_from(about.len()) else {
        return refused("too large");
    };
    if len > max {
        return refused("too large");
    }
    // room for all of it at once: what is read may be a secret, and a buffer that grows
    // leaves copies of it behind
    let mut bytes = Vec::with_capacity(len + 1);
    file.take(len as u64).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Whether [`save`] may write `path`: absolute, no `..`, and not under
/// [`NETWORK_SHARES`].
pub fn writable_path(path: &Path) -> bool {
    path.is_absolute()
        && !path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        && !path.starts_with(NETWORK_SHARES)
        && path.file_name().is_some()
}

fn refuse(path: &Path, why: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!(
            "{}: {why}, so not a place for the settings (Tern never writes to a network share)",
            path.display()
        ),
    )
}

/// Writes `text` to `path` atomically: `<path>.tmp` written and flushed to the device, then
/// renamed over `path`, then the directory flushed. The directory is made if missing.
/// Refuses a path [`writable_path`] refuses, a directory reached through a symbolic link,
/// and a store that is a link or not a regular file (the module's top comment). The settings
/// themselves go through [`save_store`].
pub fn save(path: &Path, text: &str) -> io::Result<()> {
    save_bytes(path, text.as_bytes())
}

/// Writes the settings `text` to `path` as [`save`] does, with [`STORE_MODE`].
pub fn save_store(path: &Path, text: &str) -> io::Result<()> {
    save_with_mode(path, text.as_bytes(), STORE_MODE)
}

/// Gives the settings' file `path` [`STORE_MODE`] when others than its owner may do anything
/// with it, its text as it is; whether they could. No file there is no error; anything but a
/// regular file, or a folder [`save`] refuses, is.
pub fn keep_private(path: &Path) -> io::Result<bool> {
    let (true, Some(dir), Some(name)) = (writable_path(path), path.parent(), path.file_name())
    else {
        return Err(refuse(path, "a relative path or one under the shares"));
    };
    if !dir.exists() {
        return Ok(false);
    }
    let file = match open_to_read(&inside(&hold_dir(dir)?, name), 0) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let about = file.metadata()?;
    if !about.is_file() {
        return Err(refuse(path, "not a regular file"));
    }
    if about.mode() & 0o077 == 0 {
        return Ok(false);
    }
    file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(STORE_MODE))?;
    Ok(true)
}

/// Writes `bytes` to `path` as [`save`] writes a store, with the same checks: for the
/// library's picture cache (`tern-library`'s `pictures`), on the box's own card.
pub fn save_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    save_in(path, bytes, None, false)
}

/// Writes `bytes` to `path` as [`save_bytes`] does, the file's permission bits `mode`
/// whatever the program's umask: the temporary file is made with them (never wider, not
/// even for a moment) and set to them exactly before it is renamed over `path`. For the
/// media sources' list (0644: the root helper reads it) and their passwords (0600), on the
/// box's own storage (docs/decisions/0014-media-sources-in-settings.md).
pub fn save_with_mode(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    save_in(path, bytes, Some(mode & 0o777), false)
}

/// Writes `bytes` to `path` as [`save_with_mode`] does, and before the rename reads the
/// temporary file back and compares it: a file that reads back otherwise is removed, and
/// `path` stays as it was (`InvalidData`). It is read past the kernel's cache (`O_DIRECT`),
/// so from the card, where the file system can; the card's own cache can't be passed. For
/// the weekly backup, on a card known to give wrong data (ADR-0023).
pub fn save_checked(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    save_in(path, bytes, Some(mode & 0o777), true)
}

fn save_in(path: &Path, bytes: &[u8], mode: Option<u32>, check: bool) -> io::Result<()> {
    if !writable_path(path) {
        return Err(refuse(path, "a relative path or one under the shares"));
    }
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "no directory"));
    };
    let held = hold_dir(dir).map_err(|e| match e.kind() {
        io::ErrorKind::PermissionDenied => e,
        _ => io::Error::new(e.kind(), format!("{}: {e}", dir.display())),
    })?;
    write_in(&held, name, bytes, mode, check).map_err(|e| match e.kind() {
        io::ErrorKind::PermissionDenied => e,
        _ => io::Error::new(e.kind(), format!("{}: {e}", path.display())),
    })
}

/// Makes the folder `dir` on the box's own storage if it is missing, as [`save`] makes the
/// store's: refused under the shares (by the path's text and by its real path) and through a
/// symbolic link. For the library's database, which SQLite opens in it.
pub fn make_dir(dir: &Path) -> io::Result<()> {
    if !writable_path(dir) {
        return Err(refuse(dir, "a relative path or one under the shares"));
    }
    hold_dir(dir).map(drop)
}

/// [`make_dir`], and only the program's own user may look into it (0700, whatever it was): for
/// the backups, which hold keys and passwords.
pub fn make_private_dir(dir: &Path) -> io::Result<()> {
    if !writable_path(dir) {
        return Err(refuse(dir, "a relative path or one under the shares"));
    }
    hold_dir(dir)?.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
}

/// Removes the file `path` on the box's own storage (a picture the cache drops), with
/// [`save`]'s checks: refused under the shares (by the path's text and by its folder's real
/// path) and through a symbolic link on the way; a link itself is removed, never its target.
/// A file already gone is no error.
pub fn remove(path: &Path) -> io::Result<()> {
    if !writable_path(path) {
        return Err(refuse(path, "a relative path or one under the shares"));
    }
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "no directory"));
    };
    if std::fs::symlink_metadata(dir).is_err() {
        return Ok(());
    }
    let held = hold_dir(dir)?;
    match std::fs::remove_file(inside(&held, name)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Renames the file `from` to `to`, both in one folder on the box's own storage (the
/// library's database made anew put in a damaged one's place: `tern-library`'s
/// `store::repair`), with [`save`]'s checks; what is at `to` is replaced, and the folder is
/// flushed, so that a later rename is never on the card without this one.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    if !writable_path(from) || !writable_path(to) {
        return Err(refuse(from, "a relative path or one under the shares"));
    }
    let (Some(dir), Some(old), Some(new)) = (from.parent(), from.file_name(), to.file_name())
    else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "no directory"));
    };
    if to.parent() != Some(dir) {
        return Err(refuse(to, "another folder than the file's"));
    }
    std::fs::symlink_metadata(from)?;
    let held = hold_dir(dir)?;
    std::fs::rename(inside(&held, old), inside(&held, new))?;
    let _ = held.sync_all();
    Ok(())
}

/// Removes the folder `dir` on the box's own storage once it is empty (a film's, whose kept
/// subtitles are gone: `tern-library`'s `subtitles::keep`), with [`remove`]'s checks. One
/// already gone is no error; one that holds anything is.
pub fn remove_empty_dir(dir: &Path) -> io::Result<()> {
    if !writable_path(dir) {
        return Err(refuse(dir, "a relative path or one under the shares"));
    }
    let (Some(parent), Some(name)) = (dir.parent(), dir.file_name()) else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "no directory"));
    };
    if std::fs::symlink_metadata(parent).is_err() {
        return Ok(());
    }
    let held = hold_dir(parent)?;
    match std::fs::remove_dir(inside(&held, name)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// A directory opened for what is done inside it: never through a link at its last step.
fn open_dir(path: &Path) -> io::Result<File> {
    File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
}

/// `name` inside the directory `held` is open on, whatever that directory's path is now.
fn inside(held: &File, name: &OsStr) -> PathBuf {
    let mut p = PathBuf::from(format!("/proc/self/fd/{}", held.as_raw_fd()));
    p.push(name);
    p
}

/// `dir`, held open: its deepest existing part checked by its real path and by the
/// descriptor's own device and inode before anything is made, then the rest made and held
/// one directory at a time.
fn hold_dir(dir: &Path) -> io::Result<File> {
    if !Path::new("/proc/self/fd").is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no /proc: the settings can't be saved safely",
        ));
    }
    let mut existing = dir;
    loop {
        match std::fs::symlink_metadata(existing) {
            Ok(_) => break,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                existing = existing.parent().ok_or(e)?;
            }
            Err(e) => return Err(e),
        }
    }
    let through_a_link = || refuse(dir, "reached through a symbolic link");
    // a link at its last step: ELOOP
    let mut held = open_dir(existing).map_err(|e| match e.raw_os_error() {
        Some(libc::ELOOP) | Some(libc::ENOTDIR) => through_a_link(),
        _ => e,
    })?;
    let real = std::fs::canonicalize(existing)?;
    let (h, r) = (held.metadata()?, std::fs::metadata(&real)?);
    if real != existing
        || real.starts_with(NETWORK_SHARES)
        || (h.dev(), h.ino()) != (r.dev(), r.ino())
    {
        return Err(through_a_link());
    }
    let rest = dir.strip_prefix(existing).map_err(|_| through_a_link())?;
    for part in rest.components() {
        let Component::Normal(name) = part else {
            return Err(through_a_link());
        };
        match std::fs::create_dir(inside(&held, name)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        held = open_dir(&inside(&held, name)).map_err(|e| match e.raw_os_error() {
            Some(libc::ELOOP) | Some(libc::ENOTDIR) => through_a_link(),
            _ => e,
        })?;
    }
    Ok(held)
}

/// Whether the file `path` holds exactly `bytes`, read past the kernel's cache where the file
/// system can (`O_DIRECT`, which wants the buffer, the place in the file and the length to be
/// whole blocks).
fn holds(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    const BLOCK: usize = 4096;
    let direct = match open_to_read(path, libc::O_DIRECT) {
        Ok(file) => file,
        // the file system has no such reads
        Err(e) if e.raw_os_error() == Some(libc::EINVAL) => {
            return Ok(read_whole(path, bytes.len())? == bytes);
        }
        Err(e) => return Err(e),
    };
    if direct.metadata()?.len() != bytes.len() as u64 {
        return Ok(false);
    }
    let whole = bytes.len().next_multiple_of(BLOCK);
    let mut room = vec![0u8; whole + BLOCK];
    let from = room.as_ptr().align_offset(BLOCK);
    let Some(room) = room.get_mut(from..from.saturating_add(whole)) else {
        return Ok(read_whole(path, bytes.len())? == bytes);
    };
    let mut read = 0;
    // the last read is of a part of a block, which only the file's end gives
    while read < bytes.len() && read % BLOCK == 0 {
        match (&direct).read(&mut room[read..]) {
            Ok(0) => break,
            Ok(n) => read += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let same = read == bytes.len() && room[..read] == *bytes;
    // it may be a secret's copy
    room.fill(0);
    std::hint::black_box(&room);
    Ok(same)
}

/// The store `name` written inside the directory `held`: the temporary file, its flush, with
/// `check` its reading back, the rename, the directory's flush.
fn write_in(
    held: &File,
    name: &OsStr,
    bytes: &[u8],
    mode: Option<u32>,
    check: bool,
) -> io::Result<()> {
    let target = inside(held, name);
    let mut tmp_name = name.to_os_string();
    tmp_name.push(".tmp");
    let tmp = inside(held, &tmp_name);
    match std::fs::symlink_metadata(&target) {
        Ok(m) if !m.file_type().is_file() => {
            return Err(refuse(
                Path::new(name),
                "a symbolic link or not a regular file",
            ));
        }
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    // a leftover temporary file (a power cut's, or a link) goes (a link itself, never what
    // it points to), and the new one is made only where nothing is
    match std::fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .mode(mode.unwrap_or(0o666))
            .open(&tmp)?;
        if let Some(mode) = mode {
            // fchmod on the file made: the umask can narrow `mode` at creation, never widen it
            file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode))?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    if check && !matches!(holds(&tmp, bytes), Ok(true)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the file doesn't read back as it was written",
        ));
    }
    std::fs::rename(&tmp, &target)?;
    // the rename itself reaches the card with the directory
    let _ = held.sync_all();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_values_comments_and_unknown_keys_survive_a_rewrite() {
        let text = "# mine\nvideo.auto=off\n\nsome.future.key = 42 \naudio.dts=on\n";
        let (mut s, w) = Store::parse(text.as_bytes());
        assert_eq!(w, None);
        assert_eq!(s.get("video.auto"), Some("off"));
        assert_eq!(s.get("some.future.key"), Some("42"));
        assert!(s.set("audio.dts", "off"));
        assert!(!s.set("audio.dts", "off"), "no change");
        assert!(s.set("video.modes_off", "3840x2160@23.976"));
        assert_eq!(
            s.to_text(),
            "# mine\nvideo.auto=off\n\nsome.future.key=42\naudio.dts=off\nvideo.modes_off=3840x2160@23.976\n"
        );
        assert!(s.remove("video.auto") && !s.remove("video.auto"));
        let (again, w) = Store::parse(s.to_text().as_bytes());
        assert_eq!(w, None);
        assert_eq!(again, s);
    }

    #[test]
    fn a_new_store_says_what_it_is_and_reads_back() {
        let mut s = Store::new();
        s.set("player.audio_language", "eng");
        let text = s.to_text();
        assert!(text.starts_with("# Tern's settings"));
        let (back, w) = Store::parse(text.as_bytes());
        assert_eq!(w, None);
        assert_eq!(back.get("player.audio_language"), Some("eng"));
        assert_eq!(back.entries().count(), 1);
    }

    #[test]
    fn bad_lines_are_skipped_with_one_warning() {
        let mut bytes = b"video.auto=on\nnot a setting\nkey with space=1\n=x\n".to_vec();
        bytes.extend_from_slice(b"audio.dts=\xff\xfe\n");
        bytes.extend_from_slice(b"audio.ac3=on\r\n");
        bytes.extend_from_slice(b"bell=\x07\n");
        let (s, w) = Store::parse(&bytes);
        let w = w.expect("a warning");
        assert!(
            w.contains("skipped 5 line(s)") && w.contains("line 2"),
            "{w}"
        );
        assert!(!w.contains("not a setting"), "no line's text in the log");
        assert_eq!(s.get("video.auto"), Some("on"));
        assert_eq!(s.get("audio.ac3"), Some("on"));
        assert_eq!(s.entries().count(), 2);
    }

    #[test]
    fn a_corrupt_or_huge_file_falls_back_to_nothing() {
        let garbage: Vec<u8> = (0..4096u32).map(|i| (i * 7919 % 251) as u8).collect();
        let (s, w) = Store::parse(&garbage);
        assert!(w.is_some());
        // whatever it is, nothing from it can be a setting that isn't one
        for (k, v) in s.entries() {
            assert!(valid_key(k) && valid_value(v));
        }
        let huge = vec![b'a'; MAX_BYTES + 1];
        let (s, w) = Store::parse(&huge);
        assert_eq!(s, Store::new());
        assert!(w.expect("a warning").contains("not read"));
        assert_eq!(Store::parse(b""), (Store::new(), None));
    }

    #[test]
    fn the_last_of_repeated_keys_wins() {
        let (s, _) = Store::parse(b"a=1\nb=2\na=3\n");
        assert_eq!(s.get("a"), Some("3"));
        let entries: Vec<_> = s.entries().collect();
        assert_eq!(
            entries,
            [("a", "3"), ("b", "2")],
            "in the first one's place"
        );
    }

    #[test]
    fn a_full_file_of_distinct_keys_reads_in_one_pass() {
        let mut text = String::new();
        let mut n = 0;
        while text.len() + 16 < MAX_BYTES {
            text.push_str(&format!("k{n}=1\n"));
            n += 1;
        }
        let t0 = std::time::Instant::now();
        let (s, w) = Store::parse(text.as_bytes());
        assert_eq!(w, None);
        assert_eq!(s.entries().count(), n);
        assert!(
            t0.elapsed() < std::time::Duration::from_secs(1),
            "{:?}",
            t0.elapsed()
        );
    }

    #[test]
    fn nothing_that_could_break_the_file_is_set() {
        let mut s = Store::new();
        assert!(!s.set("a\nb", "1"));
        assert!(!s.set("a", "1\nb=2"));
        assert!(!s.set("", "1"));
        assert!(!s.set("a", &"x".repeat(MAX_VALUE + 1)));
        assert_eq!(s.entries().count(), 0);
    }

    #[test]
    fn the_store_is_never_under_the_shares() {
        assert!(writable_path(Path::new(STORE_PATH)));
        assert!(!writable_path(Path::new(
            "/storage/network/films/settings.conf"
        )));
        assert!(!writable_path(Path::new("/storage/network")));
        assert!(!writable_path(Path::new(
            "/storage/.config/../network/a/settings.conf"
        )));
        assert!(!writable_path(Path::new("settings.conf")));
        assert!(!Path::new(STORE_PATH).starts_with(NETWORK_SHARES));
        assert!(
            save(Path::new("/storage/network/x/settings.conf"), "a=1\n").is_err(),
            "refused before touching anything"
        );
    }

    /// A fresh directory of the test's own under the system's temporary one, by its real
    /// path (save refuses a path through a link, and the temporary directory may be one).
    fn scratch(line: u32) -> std::path::PathBuf {
        let base = std::fs::canonicalize(std::env::temp_dir()).expect("the temp dir");
        let dir = base.join(format!("tern-store-test-{}-{line}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch dir");
        dir
    }

    #[test]
    fn make_dir_makes_the_missing_folders_and_refuses_links_and_shares() {
        use std::os::unix::fs::symlink;
        let dir = scratch(line!());
        let deep = dir.join("a").join("b");
        make_dir(&deep).expect("made");
        assert!(deep.is_dir());
        make_dir(&deep).expect("there already");
        let elsewhere = dir.join("elsewhere");
        std::fs::create_dir(&elsewhere).expect("dir");
        symlink(&elsewhere, dir.join("linked")).expect("link");
        let e = make_dir(&dir.join("linked").join("c")).expect_err("refused");
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(std::fs::read_dir(&elsewhere).expect("list").count(), 0);
        let e = make_dir(Path::new("/storage/network/share/x")).expect_err("refused");
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_refuses_links_and_writes_nothing_through_them() {
        use std::os::unix::fs::symlink;
        let dir = scratch(line!());
        let elsewhere = dir.join("elsewhere");
        std::fs::create_dir(&elsewhere).expect("dir");
        // the store's directory a link to another
        symlink(&elsewhere, dir.join("linked")).expect("link");
        let through = dir.join("linked").join("settings.conf");
        assert!(writable_path(&through), "the text alone looks fine");
        let e = save(&through, "a=1\n").expect_err("refused");
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(std::fs::read_dir(&elsewhere).expect("list").count(), 0);
        // a link where the temporary file goes: removed, not followed
        let victim = elsewhere.join("victim");
        std::fs::write(&victim, "keep me\n").expect("victim");
        let real = dir.join("real");
        std::fs::create_dir(&real).expect("dir");
        let path = real.join("settings.conf");
        symlink(&victim, real.join("settings.conf.tmp")).expect("link");
        save(&path, "a=1\n").expect("saved beside the link");
        assert_eq!(
            std::fs::read_to_string(&victim).expect("victim"),
            "keep me\n"
        );
        assert_eq!(std::fs::read_to_string(&path).expect("store"), "a=1\n");
        assert!(
            !std::fs::symlink_metadata(&path)
                .expect("store")
                .file_type()
                .is_symlink()
        );
        assert!(std::fs::symlink_metadata(real.join("settings.conf.tmp")).is_err());
        // the store itself a link: refused, the link and its target left as they are
        let linked_store = dir.join("other");
        std::fs::create_dir(&linked_store).expect("dir");
        let store = linked_store.join("settings.conf");
        symlink(&victim, &store).expect("link");
        assert!(save(&store, "a=2\n").is_err());
        assert_eq!(
            std::fs::read_to_string(&victim).expect("victim"),
            "keep me\n"
        );
        assert!(
            std::fs::symlink_metadata(&store)
                .expect("link")
                .file_type()
                .is_symlink()
        );
        // and load doesn't read through it either
        let (s, w) = load(&store);
        assert_eq!(s, Store::new());
        assert!(w.expect("a warning").contains("symbolic link"));
        std::fs::remove_dir_all(&dir).expect("cleaned up");
    }

    #[test]
    fn nothing_is_made_through_a_linked_ancestor() {
        use std::os::unix::fs::symlink;
        let dir = scratch(line!());
        let target = dir.join("target");
        std::fs::create_dir(&target).expect("dir");
        symlink(&target, dir.join("link")).expect("link");
        let path = dir.join("link").join("a").join("b").join("settings.conf");
        assert!(writable_path(&path), "the text alone looks fine");
        let e = save(&path, "a=1\n").expect_err("refused");
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(
            std::fs::read_dir(&target).expect("list").count(),
            0,
            "nothing made"
        );
        // a missing directory below a real one is made, one at a time
        let path = dir.join("real").join("a").join("settings.conf");
        save(&path, "a=1\n").expect("saved");
        assert_eq!(std::fs::read_to_string(&path).expect("store"), "a=1\n");
        std::fs::remove_dir_all(&dir).expect("cleaned up");
    }

    #[test]
    fn a_directory_swapped_after_the_check_changes_nothing() {
        use std::os::unix::fs::symlink;
        let dir = scratch(line!());
        let store_dir = dir.join("store");
        let elsewhere = dir.join("elsewhere");
        std::fs::create_dir(&elsewhere).expect("dir");
        let held = hold_dir(&store_dir).expect("held");
        // the checked directory moved away and a link to another put in its place
        let moved = dir.join("moved");
        std::fs::rename(&store_dir, &moved).expect("moved");
        symlink(&elsewhere, &store_dir).expect("link");
        write_in(&held, OsStr::new("settings.conf"), b"a=1\n", None, false).expect("written");
        assert_eq!(std::fs::read_dir(&elsewhere).expect("list").count(), 0);
        assert_eq!(
            std::fs::read_to_string(moved.join("settings.conf")).expect("store"),
            "a=1\n",
            "in the directory held"
        );
        // and through the link now there, a save is refused
        assert!(save(&store_dir.join("settings.conf"), "a=2\n").is_err());
        assert_eq!(std::fs::read_dir(&elsewhere).expect("list").count(), 0);
        std::fs::remove_dir_all(&dir).expect("cleaned up");
    }

    #[test]
    fn load_reads_a_bounded_regular_file_only() {
        let dir = scratch(line!());
        let big = dir.join("big.conf");
        std::fs::write(&big, vec![b'#'; MAX_BYTES * 4]).expect("big");
        let (s, w) = load(&big);
        assert_eq!(s, Store::new());
        assert!(w.expect("a warning").contains("not read"));
        let just = dir.join("just.conf");
        let mut text = "a=1\n".to_string();
        text.push_str(&"#".repeat(MAX_BYTES - text.len()));
        std::fs::write(&just, &text).expect("just");
        assert_eq!(
            load(&just).0.get("a"),
            Some("1"),
            "exactly the limit is read"
        );
        // a directory (or a FIFO, a device) is not a settings file, and doesn't hang
        let (s, w) = load(&dir);
        assert_eq!(s, Store::new());
        assert!(w.expect("a warning").contains("not a regular file"));
        let fifo = dir.join("fifo.conf");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        if made.is_ok_and(|s| s.success()) {
            let (s, w) = load(&fifo);
            assert_eq!(s, Store::new());
            assert!(w.expect("a warning").contains("not a regular file"));
        }
        let (s, w) = load(Path::new("/dev/zero"));
        assert_eq!(s, Store::new());
        assert!(w.expect("a warning").contains("not a regular file"));
        std::fs::remove_dir_all(&dir).expect("cleaned up");
    }

    #[test]
    fn save_replaces_the_file_whole_and_load_reads_it() {
        let dir = scratch(line!());
        let path = dir.join("sub").join("settings.conf");
        assert_eq!(load(&path), (Store::new(), None), "missing: empty, quiet");
        let mut s = Store::new();
        s.set("video.auto", "off");
        save(&path, &s.to_text()).expect("saved");
        s.set("audio.dts", "off");
        save(&path, &s.to_text()).expect("saved again");
        let (back, w) = load(&path);
        assert_eq!(w, None);
        assert_eq!(
            back.to_text(),
            s.to_text(),
            "the header comment read back as one"
        );
        assert_eq!(back.get("audio.dts"), Some("off"));
        assert!(!dir.join("sub").join("settings.conf.tmp").exists());
        std::fs::remove_dir_all(&dir).expect("cleaned up");
    }

    /// A file saved with a mode has exactly it, over an older file of other bits too, and
    /// the shares are refused as for any save.
    #[test]
    fn a_mode_is_the_file_s_whatever_the_umask() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch(line!());
        let path = dir.join("cfg").join("list.conf");
        let secret = dir.join("cfg").join("list.secrets");
        let mode = |p: &Path| std::fs::metadata(p).expect("there").permissions().mode() & 0o777;
        save(&secret, "older\n").expect("saved");
        save_with_mode(&path, b"[a]\n", 0o644).expect("saved");
        save_with_mode(&secret, b"[a]\npassword=invented\n", 0o600).expect("saved");
        assert_eq!(mode(&path), 0o644);
        assert_eq!(mode(&secret), 0o600);
        assert_eq!(
            std::fs::read(&secret).ok(),
            Some(b"[a]\npassword=invented\n".to_vec())
        );
        assert!(!dir.join("cfg").join("list.secrets.tmp").exists());
        assert!(save_with_mode(Path::new("/storage/network/a/x.conf"), b"", 0o600).is_err());
        std::fs::remove_dir_all(&dir).expect("cleaned up");
    }

    /// The settings hold keys: only their owner's, a file of an older Tern's too.
    #[test]
    fn the_settings_are_for_their_owner_alone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch(line!());
        let path = dir.join("tern-shell").join("settings.conf");
        let mode = |p: &Path| std::fs::metadata(p).expect("there").permissions().mode() & 0o777;
        assert_eq!(keep_private(&path).ok(), Some(false), "no file, no folder");
        assert!(!dir.join("tern-shell").exists());
        save_with_mode(&path, b"a=1\n", 0o644).expect("saved");
        assert_eq!(keep_private(&path).ok(), Some(true));
        assert_eq!((mode(&path), load(&path).0.get("a")), (0o600, Some("1")));
        assert_eq!(keep_private(&path).ok(), Some(false), "once");
        save_with_mode(&path, b"a=1\n", 0o644).expect("saved");
        save_store(&path, "a=2\n").expect("saved");
        assert_eq!((mode(&path), load(&path).0.get("a")), (0o600, Some("2")));
        // through no link, and nothing on a share
        let link = dir.join("tern-shell").join("link.conf");
        std::os::unix::fs::symlink(&path, &link).expect("a link");
        assert!(keep_private(&link).is_err());
        assert!(keep_private(&dir.join("tern-shell")).is_err());
        assert!(keep_private(Path::new("/storage/network/films/settings.conf")).is_err());
        assert!(save_store(Path::new("/storage/network/films/settings.conf"), "").is_err());
        std::fs::remove_dir_all(&dir).expect("cleaned up");
    }

    #[test]
    fn a_file_is_renamed_within_its_folder_on_the_box_only() {
        let dir = scratch(line!());
        let (a, b) = (dir.join("a"), dir.join("b"));
        save_bytes(&a, b"new").expect("saved");
        save_bytes(&b, b"old").expect("saved");
        rename(&a, &b).expect("renamed");
        assert!(!a.exists());
        assert_eq!(std::fs::read(&b).ok(), Some(b"new".to_vec()), "replaced");
        assert!(rename(&a, &b).is_err_and(|e| e.kind() == io::ErrorKind::NotFound));
        assert!(rename(&b, &dir.join("sub").join("b")).is_err(), "elsewhere");
        let share = Path::new("/storage/network/share");
        assert!(rename(&b, &share.join("b")).is_err());
        assert!(rename(&share.join("b"), &share.join("c")).is_err());
        assert!(b.exists());
        std::fs::remove_dir_all(&dir).expect("cleaned up");
    }

    #[test]
    fn bytes_are_saved_and_removed_on_the_box_only() {
        let dir = scratch(line!());
        let path = dir.join("pictures").join("ab").join("x.img");
        save_bytes(&path, &[0xff, 0xd8, 0xff, 0]).expect("saved");
        assert_eq!(std::fs::read(&path).ok(), Some(vec![0xff, 0xd8, 0xff, 0]));
        remove(&path).expect("removed");
        assert!(!path.exists());
        remove(&path).expect("gone already: no error");
        remove(&dir.join("nowhere").join("x")).expect("no folder: nothing to do");
        for bad in [
            "/storage/network/share/x.img",
            "relative/x.img",
            "/storage/.cache/../network/x",
        ] {
            assert!(save_bytes(Path::new(bad), b"x").is_err(), "{bad}");
            assert!(remove(Path::new(bad)).is_err(), "{bad}");
        }
        // a link to elsewhere on the way: refused, nothing removed through it
        let real = dir.join("real");
        std::fs::create_dir_all(&real).expect("made");
        std::fs::write(real.join("keep"), b"k").expect("written");
        std::os::unix::fs::symlink(&real, dir.join("link")).expect("linked");
        assert!(remove(&dir.join("link").join("keep")).is_err());
        assert!(real.join("keep").exists());
        std::fs::remove_dir_all(&dir).expect("cleaned up");
    }

    #[test]
    fn a_checked_save_reads_back_and_a_whole_read_has_a_cap() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch(line!()).join("private");
        make_private_dir(&dir).expect("made");
        let mode = |p: &Path| std::fs::metadata(p).expect("there").permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        std::fs::set_permissions(&dir, PermissionsExt::from_mode(0o755)).expect("widened");
        make_private_dir(&dir).expect("narrowed again");
        assert_eq!(mode(&dir), 0o700);
        let path = dir.join("backup.txt");
        for len in [0, 1, 4095, 4096, 4097, 8192, 700_001] {
            let bytes: Vec<u8> = (0..len as u32).map(|i| (i * 31 % 251) as u8).collect();
            save_checked(&path, &bytes, 0o600).expect("saved");
            assert_eq!(mode(&path), 0o600);
            assert!(read_whole(&path, len).expect("read") == bytes, "{len}");
            assert!(holds(&path, &bytes).expect("compared"));
            if len > 0 {
                let e = read_whole(&path, len - 1).expect_err("over the cap");
                assert_eq!(e.kind(), io::ErrorKind::InvalidData);
                let mut other = bytes.clone();
                other[len - 1] ^= 1;
                assert!(!holds(&path, &other).expect("compared"), "{len}");
                assert!(!holds(&path, &bytes[..len - 1]).expect("compared"), "{len}");
            }
        }
        let names: Vec<_> = std::fs::read_dir(&dir).expect("listed").flatten().collect();
        assert_eq!(names.len(), 1, "no temporary file left");
        let link = dir.join("link");
        std::os::unix::fs::symlink(&path, &link).expect("a link");
        assert!(read_whole(&link, usize::MAX).is_err(), "not through a link");
        assert!(read_whole(&dir, usize::MAX).is_err(), "a folder is no file");
        assert!(save_checked(&link, b"x", 0o600).is_err());
        assert!(make_private_dir(Path::new("/storage/network/x")).is_err());
        let _ = std::fs::remove_dir_all(dir.parent().expect("the scratch dir"));
    }
}
