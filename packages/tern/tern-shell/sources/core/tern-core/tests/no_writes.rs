// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The guard for "Tern never writes to a network share" (CLAUDE.md, "Working rules";
//! docs/tern-shell/architecture.md, "Read-only media"): scans the program's own sources for
//! file-system write calls and fails on any that is not on the allow-list below, exactly
//! (a new call at an allowed place fails too, and so does an allow-list entry nothing uses).
//!
//! What is scanned: every crate's `src/**/*.rs` and `csrc/**/*.c|h`, with comments, string
//! and character literals blanked first, and test code left out (items under `#[cfg(test)]`
//! and the files of `#[cfg(test)] mod name;`), as are `build.rs`, `examples/` and `tests/`
//! (none of them is in the shipped program).
//!
//! What counts as a write: see [`RUST_WORDS`], [`RUST_PATHS`], [`RUST_MODES`], [`LIBC`] and
//! [`C_WORDS`], and in `use` lines a glob of `fs` or `libc`, an alias of `fs`, `File` or
//! `OpenOptions`, a `libc` or `fs` writer imported by name, and `process::Command`.
//! `avformat_open_input` counts too: FFmpeg gets a descriptor or memory, never a path, and
//! its two calls are in csrc/ffshim.c. So do SQLite's openers (`sqlite3_open*`), the flags
//! that open a database read-write or create it, and tern-library's safe opener
//! (`Connection::open_writable`): the library's database is the program's one SQLite file.
//! `every_kind_of_write_is_caught` runs the scanner over a sample of each.
//!
//! What it doesn't see: a write mode passed as a variable to an allowed `OpenOptions` site
//! (tern-input's private `open_device(path, write)`); an alias made outside a `use` line
//! (`let w = std::fs::write;`); a name built by a macro or `include!`d from elsewhere; an FFI
//! function declared under another name (`#[link_name]`); a C library writing on its own
//! (FFmpeg is held by its `io_open` refusal in csrc/ffshim.c, not by this scan). It reads
//! text, so a determined change can get past it; it is there to stop an accidental one.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// The known writers and device opens, by file (relative to `sources/`), word and count.
const ALLOWED: &[(&str, &str, usize, &str)] = &[
    // the library's HTTPS: FFmpeg's I/O opened read-write on `tls://<host>:443` only (one of
    // tern-library's HOSTS: TMDB's, MDBList's, OpenSubtitles.com's, IntroDB's, checked in Rust; `protocol_whitelist` tls,tcp: no `file`
    // protocol can be reached), to write the request and read the answer on the socket
    (
        "core/tern-library/csrc/ffpic.c",
        "avio_open2",
        1,
        "tern_tls_open: a TLS socket to one of tern-library's HOSTS (protocol_whitelist tls,tcp)",
    ),
    (
        "core/tern-library/csrc/ffpic.c",
        "AVIO_FLAG_READ_WRITE",
        1,
        "tern_tls_open: the socket written (the request) and read (the answer)",
    ),
    (
        "core/tern-core/src/readonly.rs",
        "File::options",
        1,
        "the read-only media opener (O_RDONLY: no write mode)",
    ),
    // the settings store: one module; its path is a constant on the box's own card, and
    // store::save refuses anything under /storage/network, by the path's text and by its
    // directory's real path, works inside the directory it checked and holds open, and
    // follows no symbolic link (store.rs's top comment)
    (
        "core/tern-core/src/store.rs",
        "File::options",
        2,
        "store::open_to_read (read-only, O_NOFOLLOW: store::load, read_whole and what \
         save_checked reads back) and open_dir (read-only, O_DIRECTORY | O_NOFOLLOW: the \
         directory save holds)",
    ),
    (
        "core/tern-core/src/store.rs",
        "create_dir",
        1,
        "store::save, store::make_dir (the library's folder) and store::make_private_dir (the \
         backups', ADR-0023): a missing directory, inside the one held",
    ),
    (
        "core/tern-core/src/store.rs",
        "remove_file",
        3,
        "store::save: a leftover temporary file (a link itself, never its target), and \
         save_checked's own when it doesn't read back as written; \
         store::remove: a picture the library's cache drops, inside the folder held, refused \
         under the shares as save is",
    ),
    (
        "core/tern-core/src/store.rs",
        "remove_dir",
        1,
        "store::remove_empty_dir: a film's folder of subtitles got online (ADR-0021), in the \
         box's cache, once empty; refused under the shares as save is",
    ),
    (
        "core/tern-core/src/store.rs",
        "OpenOptions",
        1,
        "store::save: the temporary file beside the store, O_EXCL | O_NOFOLLOW",
    ),
    (
        "core/tern-core/src/store.rs",
        ".write(true)",
        1,
        "store::save: the temporary file, as above",
    ),
    (
        "core/tern-core/src/store.rs",
        "create_new",
        1,
        "store::save: the temporary file only where nothing is (O_CREAT | O_EXCL)",
    ),
    (
        "core/tern-core/src/store.rs",
        ".create_new(true)",
        1,
        "store::save: the same call, as a mode",
    ),
    (
        "core/tern-core/src/store.rs",
        "set_permissions",
        3,
        "store::save_with_mode: the temporary file's own bits (fchmod on the descriptor just \
         made), for the media sources' list (0644) and passwords (0600) in /storage/.config \
         (tern-host's sources keeper, ADR-0014), the settings (0600) and the backups (0600, \
         ADR-0023); store::make_private_dir: the backups' folder's (0700), on the descriptor \
         held; store::keep_private: the settings' file of an older Tern (0600), on the \
         descriptor of a file opened to be read, inside the folder held",
    ),
    (
        "core/tern-core/src/store.rs",
        "fs::rename",
        2,
        "store::save: the temporary file over the store (atomic); store::rename: the \
         library's database repaired, put in the damaged one's place, inside the folder held, \
         refused under the shares as save is",
    ),
    // the library's database (ADR-0013): a SQLite file on the box's own card, opened by
    // tern-library's binding (its prototype, its stand-in without SQLite, its one call, and the
    // two flags that make it read-write and created), and asked for in one place, the store's
    // Library::connect, which refuses a relative path and anything under /storage/network by
    // the path's text and by its folder's real path, and a database that is a symbolic link
    // (SQLITE_OPEN_NOFOLLOW): store.rs's top comment. A repair (store/repair.rs) makes the new
    // database beside it through the same, and attaches the damaged one to read it
    (
        "core/tern-library/src/sqlite.rs",
        "sqlite3_open_v2",
        3,
        "the binding: the C prototype, the stand-in for a build without SQLite, the call in \
         Connection::open_writable",
    ),
    (
        "core/tern-library/src/sqlite.rs",
        "SQLITE_OPEN_READWRITE",
        2,
        "the binding: the flag's definition and Connection::open_writable",
    ),
    (
        "core/tern-library/src/sqlite.rs",
        "SQLITE_OPEN_CREATE",
        2,
        "the binding: the flag's definition and Connection::open_writable",
    ),
    (
        "core/tern-library/src/store.rs",
        "Connection::open_writable",
        1,
        "Library::connect: the library's database, after refusing the shares (check_path)",
    ),
    (
        "core/tern-display/src/drm.rs",
        "OpenOptions",
        2,
        "the DRM device node, read-write by necessity (import and open)",
    ),
    (
        "core/tern-display/src/drm.rs",
        ".write(true)",
        1,
        "the DRM device node",
    ),
    // the GPU spike (an image built with TERN_UI=spike only): a measuring program that
    // takes the display itself before tern-shell starts; it opens the DRM nodes and no file
    (
        "ui/tern-gpu-spike/src/sys/drm.rs",
        "OpenOptions",
        1,
        "tern-gpu-spike: the DRM card and render nodes, read-write as KMS needs",
    ),
    (
        "ui/tern-gpu-spike/src/sys/drm.rs",
        ".write(true)",
        1,
        "tern-gpu-spike: the DRM device node",
    ),
    (
        "core/tern-display/src/sys.rs",
        "O_RDWR",
        1,
        "dma_heap_alloc: the access mode of a new dma-buf (anonymous scanout memory from \
         /dev/dma_heap, opened read-only; no file is written)",
    ),
    (
        "core/tern-input/src/sys.rs",
        "OpenOptions",
        2,
        "evdev and CEC device nodes (import and open_device)",
    ),
    // a UI's reboot or shutdown, and nothing else: systemd's own tool by its absolute path,
    // its verb fixed, no shell; it writes no file of Tern's
    (
        "core/tern-host/src/power.rs",
        "process::Command",
        1,
        "systemctl --no-block reboot|poweroff, at a UI's power request only",
    ),
    // the time zone the user picks: the service's own tool by its absolute path, its verb
    // fixed, no shell; it writes the system's zone link and LibreELEC's timezone file on the
    // box's own storage, never a share (packages/tern/tern-timezone). The choice it reads is
    // written through store::save
    (
        "core/tern-host/src/timezone.rs",
        "process::Command",
        1,
        "/usr/bin/tern-timezone once, at a change of interface.time_zone only",
    ),
    // the root helpers, each by its absolute path, its verb fixed, no shell, what is secret
    // on its standard input. SSH's choice (ADR-0017, point 4): it writes LibreELEC's
    // sshd.conf or sshd.disabled and its shadow file. WireGuard (ADR-0020): it writes its
    // config. Both on the box's own storage, never a share (packages/tern/tern-ssh,
    // packages/tern/tern-wireguard)
    (
        "core/tern-host/src/helper.rs",
        "process::Command",
        1,
        "/usr/bin/tern-ssh status|enable|disable|set-password and /usr/bin/tern-wireguard status|import -|on|off|remove, at a UI's or the setup page's request only",
    ),
    (
        "core/tern-text-ui/src/snapshot.rs",
        "create_dir_all",
        1,
        "write_png, for the examples' PNGs under .work/; the program never calls it",
    ),
    (
        "core/tern-text-ui/src/snapshot.rs",
        "File::create",
        1,
        "write_png, as above",
    ),
    (
        "core/tern-media/csrc/ffshim.c",
        "avio_open2",
        1,
        "FFmpeg's fd: protocol on the read-only descriptor, AVIO_FLAG_READ",
    ),
    (
        "core/tern-media/csrc/ffshim.c",
        "avformat_open_input",
        2,
        "the demuxer on that descriptor's I/O, or on a subtitle file read whole into memory \
         (custom I/O: FFmpeg opens no path)",
    ),
    (
        "core/tern-media/csrc/ffshim.c",
        "avio_alloc_context",
        2,
        "the spdif muxer's output, to memory (a write callback, no file); a subtitle file's \
         bytes in memory, read only (no write callback)",
    ),
];

/// Rust identifiers that create, change or remove files (whole words, anywhere).
const RUST_WORDS: &[&str] = &[
    "OpenOptions",
    "DirBuilder",
    "create_dir",
    "create_dir_all",
    "remove_file",
    "remove_dir",
    "remove_dir_all",
    "hard_link",
    "soft_link",
    "symlink",
    "symlink_file",
    "symlink_dir",
    "set_permissions",
    "set_len",
    "set_times",
    "set_modified",
    "create_new",
    "chown",
    "lchown",
    "fchown",
    "avformat_open_input",
    "avio_open",
    "avio_open2",
    "O_WRONLY",
    "O_RDWR",
    "O_CREAT",
    "O_TRUNC",
    "O_APPEND",
    "O_TMPFILE",
    // SQLite's openers and the flags that make a database writable (tern-library's binding)
    "sqlite3_open",
    "sqlite3_open_v2",
    "sqlite3_open16",
    "SQLITE_OPEN_READWRITE",
    "SQLITE_OPEN_CREATE",
];

/// Paths that write (whitespace ignored); also the same names imported from `fs` in a `use`.
const RUST_PATHS: &[&str] = &[
    "fs::write",
    "fs::rename",
    "fs::copy",
    "File::create",
    "File::create_new",
    "File::options",
    "process::Command",
    // tern-library's safe opener of a SQLite database, read-write
    "Connection::open_writable",
];

/// OpenOptions modes that write (whitespace ignored).
const RUST_MODES: &[&str] = &[
    ".write(true)",
    ".append(true)",
    ".truncate(true)",
    ".create(true)",
    ".create_new(true)",
];

/// libc functions that write to the file system, flagged as `libc::name` and as `fn name(`
/// in an `extern` block.
const LIBC: &[&str] = &[
    "open",
    "open64",
    "openat",
    "openat2",
    "creat",
    "fopen",
    "freopen",
    "mkdir",
    "mkdirat",
    "mknod",
    "mknodat",
    "unlink",
    "unlinkat",
    "rmdir",
    "rename",
    "renameat",
    "renameat2",
    "link",
    "linkat",
    "symlink",
    "symlinkat",
    "truncate",
    "ftruncate",
    "utime",
    "utimes",
    "utimensat",
    "futimens",
    "futimes",
    "chmod",
    "fchmod",
    "fchmodat",
    "chown",
    "fchown",
    "lchown",
    "fchownat",
    "mkstemp",
    "mkostemp",
    "tmpfile",
    "mkdtemp",
    "mkfifo",
    "mkfifoat",
    "fallocate",
    "posix_fallocate",
    "mount",
    "umount",
    "umount2",
    "setxattr",
    "lsetxattr",
    "fsetxattr",
    "removexattr",
    "lremovexattr",
    "fremovexattr",
    "syscall",
];

/// C words that open or write files besides [`LIBC`]'s: FFmpeg's openers and the flags that
/// ask for writing.
const C_WORDS: &[&str] = &[
    "remove",
    "avio_open",
    "avio_open2",
    "avpriv_open",
    "avpriv_tempfile",
    "avio_alloc_context",
    "avformat_open_input",
    "avformat_alloc_output_context2",
    "AVIO_FLAG_WRITE",
    "AVIO_FLAG_READ_WRITE",
    "sqlite3_open",
    "sqlite3_open_v2",
    "sqlite3_open16",
    "SQLITE_OPEN_READWRITE",
    "SQLITE_OPEN_CREATE",
    "O_WRONLY",
    "O_RDWR",
    "O_CREAT",
    "O_TRUNC",
    "O_APPEND",
    "O_TMPFILE",
];

/// The source with comments and the insides of string and character literals replaced by
/// spaces (newlines kept, so lines still count); quotes stay. `rust`: raw strings, nested
/// block comments and lifetimes (`'a`, not a literal).
fn blank(src: &str, rust: bool) -> String {
    let c: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let keep_lines = |s: &[char], out: &mut String| {
        for &ch in s {
            out.push(if ch == '\n' { '\n' } else { ' ' });
        }
    };
    let ident = |ch: char| ch.is_alphanumeric() || ch == '_';
    let mut i = 0;
    while i < c.len() {
        let prev_ident = i > 0 && ident(c[i - 1]);
        if c[i] == '/' && c.get(i + 1) == Some(&'/') {
            let end = c[i..]
                .iter()
                .position(|&x| x == '\n')
                .map_or(c.len(), |p| i + p);
            keep_lines(&c[i..end], &mut out);
            i = end;
        } else if c[i] == '/' && c.get(i + 1) == Some(&'*') {
            let (mut depth, mut j) = (1, i + 2);
            while j < c.len() && depth > 0 {
                if c[j] == '*' && c.get(j + 1) == Some(&'/') {
                    depth -= 1;
                    j += 2;
                } else if rust && c[j] == '/' && c.get(j + 1) == Some(&'*') {
                    depth += 1;
                    j += 2;
                } else {
                    j += 1;
                }
            }
            keep_lines(&c[i..j], &mut out);
            i = j;
        } else if rust
            && !prev_ident
            && (c[i] == 'r' || (c[i] == 'b' && c.get(i + 1) == Some(&'r')))
            && {
                let k = if c[i] == 'b' { i + 2 } else { i + 1 };
                let hashes = c[k..].iter().take_while(|&&x| x == '#').count();
                c.get(k + hashes) == Some(&'"')
            }
        {
            // r"…", r#"…"#, br"…"
            let k = if c[i] == 'b' { i + 2 } else { i + 1 };
            let hashes = c[k..].iter().take_while(|&&x| x == '#').count();
            let body = k + hashes + 1;
            let mut j = body;
            while j < c.len() {
                if c[j] == '"' && c[j + 1..].iter().take_while(|&&x| x == '#').count() >= hashes {
                    break;
                }
                j += 1;
            }
            out.extend(&c[i..body]);
            keep_lines(&c[body..j.min(c.len())], &mut out);
            let end = (j + 1 + hashes).min(c.len());
            out.extend(&c[j.min(c.len())..end]);
            i = end;
        } else if c[i] == '"' {
            let mut j = i + 1;
            while j < c.len() && c[j] != '"' {
                j += if c[j] == '\\' { 2 } else { 1 };
            }
            out.push('"');
            keep_lines(&c[i + 1..j.min(c.len())], &mut out);
            if j < c.len() {
                out.push('"');
            }
            i = j + 1;
        } else if c[i] == '\''
            && (!rust || c.get(i + 1) == Some(&'\\') || c.get(i + 2) == Some(&'\''))
        {
            // a character literal ('x', '\n', '\u{..}'); in Rust 'a without a close is a lifetime
            let mut j = i + 1;
            while j < c.len() && c[j] != '\'' && c[j] != '\n' {
                j += if c[j] == '\\' { 2 } else { 1 };
            }
            out.push('\'');
            keep_lines(&c[i + 1..j.min(c.len())], &mut out);
            if j < c.len() {
                out.push('\'');
            }
            i = j + 1;
        } else {
            out.push(c[i]);
            i += 1;
        }
    }
    out
}

/// Byte ranges of the items under `#[cfg(test)]`, and the names of `#[cfg(test)] mod x;`.
fn test_items(code: &str) -> (Vec<(usize, usize)>, Vec<String>) {
    let b = code.as_bytes();
    let (mut ranges, mut mods) = (Vec::new(), Vec::new());
    let mut from = 0;
    while let Some(p) = code[from..].find("#[cfg(test)]") {
        let start = from + p;
        let mut i = start + "#[cfg(test)]".len();
        let mut depth = 0i32;
        let end = loop {
            if i >= b.len() {
                break b.len();
            }
            match b[i] {
                b'(' | b'[' => depth += 1,
                b')' | b']' => depth -= 1,
                b';' if depth == 0 => {
                    let item = &code[start + "#[cfg(test)]".len()..i];
                    let words: Vec<&str> = item.split_whitespace().collect();
                    if let Some(k) = words.iter().position(|w| *w == "mod")
                        && let Some(name) = words.get(k + 1)
                    {
                        mods.push(name.to_string());
                    }
                    break i + 1;
                }
                b'{' if depth == 0 => {
                    let mut braces = 0i32;
                    let mut j = i;
                    while j < b.len() {
                        match b[j] {
                            b'{' => braces += 1,
                            b'}' => {
                                braces -= 1;
                                if braces == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                    break (j + 1).min(b.len());
                }
                _ => {}
            }
            i += 1;
        };
        ranges.push((start, end));
        from = end;
    }
    (ranges, mods)
}

fn is_ident(ch: u8) -> bool {
    ch.is_ascii_alphanumeric() || ch == b'_'
}

/// Offsets of `word` as a whole identifier in `code`.
fn words(code: &str, word: &str) -> Vec<usize> {
    let b = code.as_bytes();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(p) = code[from..].find(word) {
        let at = from + p;
        let end = at + word.len();
        if (at == 0 || !is_ident(b[at - 1])) && (end >= b.len() || !is_ident(b[end])) {
            out.push(at);
        }
        from = at + word.len();
    }
    out
}

/// `code` without whitespace, and for each of its bytes the offset in `code`.
fn squeeze(code: &str) -> (String, Vec<usize>) {
    let mut s = String::new();
    let mut at = Vec::new();
    for (i, ch) in code.char_indices() {
        if !ch.is_whitespace() {
            s.push(ch);
            at.extend(std::iter::repeat_n(i, ch.len_utf8()));
        }
    }
    (s, at)
}

/// Every write found in one file's blanked code, with its offset.
fn scan(code: &str, rust: bool) -> Vec<(usize, String)> {
    let mut hits = Vec::new();
    if !rust {
        for w in LIBC.iter().chain(C_WORDS) {
            for at in words(code, w) {
                let after = code[at + w.len()..].trim_start();
                if w.chars().all(|c| c.is_ascii_uppercase() || c == '_') || after.starts_with('(') {
                    hits.push((at, w.to_string()));
                }
            }
        }
        return hits;
    }
    for w in RUST_WORDS {
        hits.extend(words(code, w).into_iter().map(|at| (at, w.to_string())));
    }
    let (sq, at) = squeeze(code);
    let sqb = sq.as_bytes();
    for p in RUST_PATHS.iter().chain(RUST_MODES) {
        let mut from = 0;
        while let Some(i) = sq[from..].find(p) {
            let i = from + i;
            let end = i + p.len();
            let whole_end = p.starts_with('.') || end >= sqb.len() || !is_ident(sqb[end]);
            let whole_start = i == 0 || !is_ident(sqb[i - 1]) || p.starts_with('.');
            if whole_end && whole_start {
                hits.push((at[i], p.to_string()));
            }
            from = end;
        }
    }
    for f in LIBC {
        let p = format!("libc::{f}");
        hits.extend(words(&sq, &p).into_iter().map(|i| (at[i], p.clone())));
    }
    // `use std::fs::{write, …}`, `use std::fs::*`, `use std::fs::File as F`,
    // `use libc::unlink`, `use std::process::{Command}`
    for u in words(code, "use") {
        let Some(len) = code[u..].find(';') else {
            continue;
        };
        let stmt = &code[u..u + len];
        let sq: String = stmt.split_whitespace().collect();
        if !words(stmt, "fs").is_empty() {
            // (`use std::fs::write;` is already a path hit)
            for w in ["write", "rename", "copy"] {
                if !sq.contains(&format!("fs::{w}")) {
                    hits.extend(
                        words(stmt, w)
                            .into_iter()
                            .map(|i| (u + i, format!("fs::{w}"))),
                    );
                }
            }
            if sq.contains("fs::*") || (sq.contains("fs::{") && sq.contains('*')) {
                hits.push((u, "fs::*".to_string()));
            }
            let s: Vec<&str> = stmt.split_whitespace().collect();
            if s.windows(2).any(|p| {
                p[1] == "as"
                    && ["fs", "File", "OpenOptions"]
                        .iter()
                        .any(|n| p[0].trim_start_matches('{').ends_with(n))
            }) {
                hits.push((u, "fs alias".to_string()));
            }
        }
        if !words(stmt, "libc").is_empty() {
            for f in LIBC {
                if words(&sq, &format!("libc::{f}")).is_empty() {
                    hits.extend(
                        words(stmt, f)
                            .into_iter()
                            .map(|i| (u + i, format!("libc::{f}"))),
                    );
                }
            }
            if sq.contains("libc::*") || (sq.contains("libc::{") && sq.contains('*')) {
                hits.push((u, "libc::*".to_string()));
            }
        }
        if !words(stmt, "process").is_empty()
            && !words(stmt, "Command").is_empty()
            && !sq.contains("process::Command")
        {
            hits.push((u, "process::Command".to_string()));
        }
    }
    // FFI declarations: `fn open(` in `extern "C" { … }`
    let mut from = 0;
    while let Some(p) = sq[from..].find("extern\"\"{") {
        let open = from + p + "extern\"\"".len();
        let mut depth = 0;
        let mut j = open;
        while j < sqb.len() {
            match sqb[j] {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            j += 1;
        }
        let block = &sq[open..j.min(sq.len())];
        for f in LIBC {
            let decl = format!("fn{f}(");
            let mut k = 0;
            while let Some(q) = block[k..].find(&decl) {
                hits.push((at[open + k + q], format!("extern fn {f}")));
                k += q + decl.len();
            }
        }
        from = j.min(sq.len());
    }
    hits
}

/// The files the program is built from: each crate's `src/**.rs` and `csrc/**.{c,h}`, the
/// crates being `core/*`, `ui/*` and the binary, `tern-shell/` (ADR-0011's layout).
fn sources(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut crates = vec![root.join("tern-shell")];
    for side in ["core", "ui"] {
        if let Ok(dirs) = fs::read_dir(root.join(side)) {
            crates.extend(dirs.filter_map(|e| e.ok().map(|e| e.path())));
        }
    }
    let mut todo: Vec<PathBuf> = crates
        .into_iter()
        .flat_map(|c| [c.join("src"), c.join("csrc")])
        .filter(|p| p.is_dir())
        .collect();
    while let Some(dir) = todo.pop() {
        for e in fs::read_dir(&dir).expect("a source folder").flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else if matches!(
                p.extension().and_then(|x| x.to_str()),
                Some("rs" | "c" | "h")
            ) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Where `#[cfg(test)] mod name;` in `file` lives.
fn module_files(file: &Path, name: &str) -> [PathBuf; 2] {
    let dir = file.parent().unwrap_or(Path::new("."));
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let base = if matches!(stem, "lib" | "main" | "mod") {
        dir.to_path_buf()
    } else {
        dir.join(stem)
    };
    [
        base.join(format!("{name}.rs")),
        base.join(name).join("mod.rs"),
    ]
}

/// Every write in the program's code: (file relative to `sources/`, line, word).
fn find_writes(root: &Path) -> Vec<(String, usize, String)> {
    let files = sources(root);
    let mut code = BTreeMap::new();
    let mut test_files = Vec::new();
    for f in &files {
        let rust = f.extension().is_some_and(|x| x == "rs");
        let src = fs::read_to_string(f).expect("a source file");
        let blanked = blank(&src, rust);
        let mut keep = blanked.clone();
        if rust {
            let (ranges, mods) = test_items(&blanked);
            for (a, b) in ranges {
                // same length in bytes, so the next ranges still fit
                let gone: String = blanked[a..b]
                    .chars()
                    .flat_map(|c| {
                        let fill = if c == '\n' { '\n' } else { ' ' };
                        std::iter::repeat_n(fill, c.len_utf8())
                    })
                    .collect();
                keep.replace_range(a..b, &gone);
            }
            for m in mods {
                test_files.extend(module_files(f, &m));
            }
        }
        code.insert(f.clone(), (keep, rust));
    }
    let mut out = Vec::new();
    for (f, (keep, rust)) in &code {
        if test_files.contains(f) {
            continue;
        }
        let rel = f
            .strip_prefix(root)
            .unwrap_or(f)
            .to_string_lossy()
            .into_owned();
        for (at, word) in scan(keep, *rust) {
            let line = keep[..at].matches('\n').count() + 1;
            out.push((rel.clone(), line, word));
        }
    }
    out.sort();
    out
}

#[test]
fn the_program_has_no_file_system_writes_beyond_the_allow_list() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = root.canonicalize().unwrap_or(root);
    let found = find_writes(&root);
    let mut counts: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
    for (file, line, word) in &found {
        eprintln!("found {file}:{line}: {word}");
        counts
            .entry((file.clone(), word.clone()))
            .or_default()
            .push(*line);
    }
    let mut problems = Vec::new();
    for ((file, word), lines) in &counts {
        let allowed = ALLOWED
            .iter()
            .find(|(f, w, _, _)| f == file && w == word)
            .map_or(0, |a| a.2);
        if lines.len() != allowed {
            let at: Vec<String> = lines.iter().map(|l| format!("{file}:{l}")).collect();
            problems.push(format!(
                "`{word}` {} time(s), {allowed} allowed: {}",
                lines.len(),
                at.join(", ")
            ));
        }
    }
    for (file, word, n, why) in ALLOWED {
        if !counts.contains_key(&(file.to_string(), word.to_string())) {
            problems.push(format!(
                "allow-list entry unused: {file} `{word}` ({n}, {why})"
            ));
        }
    }
    assert!(
        problems.is_empty(),
        "file-system writes outside the allow-list. Tern never writes to a network share \
         (CLAUDE.md; docs/tern-shell/architecture.md, \"Read-only media\"): open media with \
         tern_core::readonly; a device node or a new writer that can't touch a share goes on \
         ALLOWED in core/tern-core/tests/no_writes.rs with its reason.\n{}",
        problems.join("\n")
    );
}

#[test]
fn the_scan_sees_writes_and_not_words_in_comments_strings_or_tests() {
    let rust = r##"
        // fs::write in a comment, /* File::create */ too
        let s = "std::fs::remove_file(x)"; let r = r#"OpenOptions"#; let c = '"';
        fn ok<'a>(x: &'a str) {}
        std::fs::write(p, b)?;
        let f = std::fs::File::create (p)?;
        use std::fs::{read, rename};
        use std::fs as f;
        o.read(true) .write( true );
        unsafe { libc::unlink(p) };
        extern "C" { fn creat(p: *const c_char, m: u32) -> c_int; }
        #[cfg(test)]
        mod tests { fn t() { std::fs::create_dir_all(d).unwrap(); } }
        #[cfg(test)]
        mod more;
        v.truncate(3); x.write_all(b); w.write(buf); Keyboard::open(p);
    "##;
    let code = blank(rust, true);
    let (ranges, mods) = test_items(&code);
    assert_eq!(mods, ["more"]);
    let mut keep = code.clone();
    for (a, b) in ranges {
        keep.replace_range(a..b, &" ".repeat(b - a));
    }
    let mut words: Vec<String> = scan(&keep, true).into_iter().map(|h| h.1).collect();
    words.sort();
    assert_eq!(
        words,
        [
            ".write(true)",
            "File::create",
            "extern fn creat",
            "fs alias",
            "fs::rename",
            "fs::write",
            "libc::unlink"
        ]
    );
    let c = "/* fopen( */ x = \"open(\"; fd = open(p, O_RDONLY); avio_open2(&pb, u, AVIO_FLAG_WRITE, 0, 0); s->io_open = f;";
    let mut cw: Vec<String> = scan(&blank(c, false), false)
        .into_iter()
        .map(|h| h.1)
        .collect();
    cw.sort();
    assert_eq!(cw, ["AVIO_FLAG_WRITE", "avio_open2", "open"]);
}

/// One sample of each kind of write, alone, and what the scan must call it.
#[test]
fn every_kind_of_write_is_caught() {
    let rust: &[(&str, &str)] = &[
        ("std::fs::write(p, b)?;", "fs::write"),
        ("fs::rename(a, b)?;", "fs::rename"),
        ("std::fs::copy(a, b)?;", "fs::copy"),
        ("let f = File::create(p)?;", "File::create"),
        ("let f = File::create_new(p)?;", "File::create_new"),
        ("let o = File::options();", "File::options"),
        ("let o = std::fs::OpenOptions::new();", "OpenOptions"),
        ("o.write(true);", ".write(true)"),
        ("o.append(true);", ".append(true)"),
        ("o.truncate(true);", ".truncate(true)"),
        ("o.create(true);", ".create(true)"),
        ("o.create_new(true);", ".create_new(true)"),
        ("std::fs::create_dir(d)?;", "create_dir"),
        ("std::fs::create_dir_all(d)?;", "create_dir_all"),
        ("std::fs::DirBuilder::new();", "DirBuilder"),
        ("std::fs::remove_file(p)?;", "remove_file"),
        ("std::fs::remove_dir(p)?;", "remove_dir"),
        ("std::fs::remove_dir_all(p)?;", "remove_dir_all"),
        ("std::fs::hard_link(a, b)?;", "hard_link"),
        ("std::os::unix::fs::symlink(a, b)?;", "symlink"),
        ("std::fs::set_permissions(p, m)?;", "set_permissions"),
        ("f.set_len(0)?;", "set_len"),
        ("f.set_times(t)?;", "set_times"),
        ("f.set_modified(t)?;", "set_modified"),
        ("std::os::unix::fs::chown(p, None, None)?;", "chown"),
        ("std::os::unix::fs::lchown(p, None, None)?;", "lchown"),
        ("std::os::unix::fs::fchown(f, None, None)?;", "fchown"),
        ("let x = libc::O_WRONLY;", "O_WRONLY"),
        ("let x = libc::O_RDWR;", "O_RDWR"),
        ("let x = libc::O_CREAT;", "O_CREAT"),
        ("let x = libc::O_TRUNC;", "O_TRUNC"),
        ("let x = libc::O_APPEND;", "O_APPEND"),
        ("let x = libc::O_TMPFILE;", "O_TMPFILE"),
        ("use std::fs::*; write(p, b)?;", "fs::*"),
        ("use std::fs::{self, *};", "fs::*"),
        ("use std::fs::{read, write};", "fs::write"),
        ("use std::fs::{rename};", "fs::rename"),
        ("use std::fs::{copy};", "fs::copy"),
        ("use std::fs as f;", "fs alias"),
        ("use std::fs::File as F; F::create(p)?;", "fs alias"),
        ("use std::fs::{OpenOptions as O};", "fs alias"),
        ("use libc::unlink; unlink(p);", "libc::unlink"),
        ("use libc::{c_int, mount};", "libc::mount"),
        ("use libc::*;", "libc::*"),
        ("std::process::Command::new(t);", "process::Command"),
        ("use std::process::{Command, Stdio};", "process::Command"),
        (
            "avformat_open_input(&mut s, p, f, o);",
            "avformat_open_input",
        ),
        ("avio_open2(&mut pb, u, 2, i, o);", "avio_open2"),
        (
            "unsafe { ffi::sqlite3_open_v2(n, &mut db, f, v) };",
            "sqlite3_open_v2",
        ),
        ("unsafe { sqlite3_open(n, &mut db) };", "sqlite3_open"),
        ("let f = SQLITE_OPEN_READWRITE;", "SQLITE_OPEN_READWRITE"),
        ("let f = SQLITE_OPEN_CREATE;", "SQLITE_OPEN_CREATE"),
        (
            "let c = sqlite::Connection::open_writable(p)?;",
            "Connection::open_writable",
        ),
    ];
    let libc_calls: Vec<(String, String)> = LIBC
        .iter()
        .flat_map(|f| {
            [
                (format!("unsafe {{ libc::{f}(p) }};"), format!("libc::{f}")),
                (
                    format!("unsafe extern \"C\" {{ fn {f}(p: *const c_char) -> c_int; }}"),
                    format!("extern fn {f}"),
                ),
            ]
        })
        .collect();
    let c: Vec<(String, String)> = LIBC
        .iter()
        .chain(C_WORDS)
        .map(|w| {
            let call = if w.chars().all(|c| c.is_ascii_uppercase() || c == '_') {
                format!("int f = {w};")
            } else {
                format!("r = {w}(a, b);")
            };
            (call, w.to_string())
        })
        .collect();
    let mut missed = Vec::new();
    let samples = rust
        .iter()
        .map(|(s, w)| (s.to_string(), w.to_string(), true))
        .chain(libc_calls.into_iter().map(|(s, w)| (s, w, true)))
        .chain(c.into_iter().map(|(s, w)| (s, w, false)));
    for (sample, word, is_rust) in samples {
        let hits: Vec<String> = scan(&blank(&sample, is_rust), is_rust)
            .into_iter()
            .map(|h| h.1)
            .collect();
        if !hits.contains(&word) {
            missed.push(format!("{sample:?}: want {word}, got {hits:?}"));
        }
    }
    assert!(missed.is_empty(), "missed:\n{}", missed.join("\n"));
}
