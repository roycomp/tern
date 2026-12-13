// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The only way tern-shell opens a media file or lists a media folder: read-only by
//! construction. Tern never writes to a network share (CLAUDE.md, "Working rules"): shares are
//! mounted read-only, and the program, too, opens what it plays and lists for reading only, so
//! it would not write even to a share mounted read-write. State that belongs to a file
//! (resume points, watched marks) is kept on the box, never next to the media.
//!
//! - [`MediaFile::open`]: `open(2)` with `O_RDONLY | O_CLOEXEC | O_NOCTTY | O_NONBLOCK`, a
//!   regular file only (a FIFO or a device named `x.mkv` is refused rather than waited on;
//!   `O_NONBLOCK` has no effect on a regular file's reads). No `O_NOATIME`: it fails with
//!   `EPERM` on files the process doesn't own, and a read-only mount updates no atime anyway.
//!   A [`MediaFile`] reads and seeks; it has no `Write`, and its descriptor can't write.
//! - [`read_dir`], [`metadata`]: `opendir(3)` (`O_RDONLY | O_DIRECTORY | O_CLOEXEC`) and
//!   `stat(2)`.
//! - [`is_mount_point`]: whether a folder is a file system of its own (a share's folder that
//!   isn't, is an empty local folder: the share isn't mounted).
//!
//! Automounts: every `stat` here is Rust's (`statx(2)` without `AT_NO_AUTOMOUNT`), which
//! mounts an autofs mount point it lands on (the kernel's `statx_lookup_flags` sets
//! `LOOKUP_AUTOMOUNT`, fs/stat.c; glibc's `stat` goes through `newfstatat`, which adds
//! `AT_NO_AUTOMOUNT`, and doesn't). Listing a folder (`getdents`) touches none of the mount
//! points in it; an entry's kind comes with it (`d_type`) where the file system gives one
//! (ext4 does), and `DirEntry::file_type` `stat`s the entry where it doesn't
//! (`DT_UNKNOWN`), which mounts.
//!
//! FFmpeg gets a [`MediaFile`]'s descriptor, never a path to open (tern-media's `ff.rs`).
//! A test in this crate (`tests/no_writes.rs`) fails the build when the workspace's program
//! code gains a file-system write call; docs/tern-shell/architecture.md, "Read-only media".

use std::fs::{self, File, Metadata, ReadDir};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

fn not_a_file() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "not a regular file")
}

/// A media file open for reading only.
#[derive(Debug)]
pub struct MediaFile(File);

impl MediaFile {
    /// Opens `path` for reading; an error for anything but a regular file. Checked before
    /// the open (a link on a share to a device node is not opened at all) and again on the
    /// descriptor (in case the path changed in between).
    pub fn open(path: &Path) -> io::Result<MediaFile> {
        if !fs::metadata(path)?.is_file() {
            return Err(not_a_file());
        }
        let file = fs::File::options()
            .read(true)
            .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
            .open(path)?;
        if !file.metadata()?.is_file() {
            return Err(not_a_file());
        }
        Ok(MediaFile(file))
    }

    pub fn len(&self) -> io::Result<u64> {
        Ok(self.0.metadata()?.len())
    }

    pub fn is_empty(&self) -> io::Result<bool> {
        Ok(self.len()? == 0)
    }
}

impl Read for MediaFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Seek for MediaFile {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.0.seek(pos)
    }
}

impl AsFd for MediaFile {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl AsRawFd for MediaFile {
    fn as_raw_fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

/// The entries of the folder `dir`.
pub fn read_dir(dir: &Path) -> io::Result<ReadDir> {
    fs::read_dir(dir)
}

/// Whether `e` is what systemd's automount answers for a path through a mount point whose
/// mount failed (`ENODEV`) or whose automount unit is stopping or gone (`EHOSTDOWN`):
/// systemd's src/core/automount.c, passed on by the kernel's `AUTOFS_DEV_IOCTL_FAIL`.
pub fn is_automount_failure(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(libc::ENODEV | libc::EHOSTDOWN))
}

/// `stat(2)` of `path`, symbolic links followed.
pub fn metadata(path: &Path) -> io::Result<Metadata> {
    fs::metadata(path)
}

/// Whether the folder `dir` is a mount point: on another device than its parent, or the
/// root. A bind mount of a folder of the same file system doesn't count (it shares the
/// device), which is fine for a network share, always a device of its own. The `stat` of
/// `dir` mounts an autofs mount point (module comment), so ask only after listing `dir`,
/// which mounts it anyway; the parent is taken by name, not through `dir/..`.
pub fn is_mount_point(dir: &Path) -> io::Result<bool> {
    let here = fs::metadata(dir)?;
    let parent = match dir.parent() {
        Some(p) if !p.as_os_str().is_empty() => fs::metadata(p)?,
        // the root, or a relative name with no parent in it
        _ => fs::metadata(dir.join(".."))?,
    };
    Ok(here.dev() != parent.dev() || here.ino() == parent.ino())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::time::SystemTime;

    /// A scratch tree, deleted (after its permissions are given back) on drop.
    pub struct Tree(pub PathBuf);

    impl Tree {
        fn new(tag: &str) -> Tree {
            let dir =
                std::env::temp_dir().join(format!("tern-core-ro-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("Show/Season 1")).expect("scratch");
            fs::write(dir.join("film.mkv"), b"\x1a\x45\xdf\xa3 not much of a film")
                .expect("scratch");
            fs::write(dir.join("Show/Season 1/e01.mkv"), b"episode").expect("scratch");
            Tree(dir)
        }

        fn walk(&self) -> Vec<PathBuf> {
            let mut out = vec![self.0.clone()];
            let mut i = 0;
            while i < out.len() {
                if out[i].is_dir() {
                    let mut more: Vec<PathBuf> = fs::read_dir(&out[i])
                        .expect("walk")
                        .map(|e| e.expect("entry").path())
                        .collect();
                    more.sort();
                    out.extend(more);
                }
                i += 1;
            }
            out
        }

        /// Every path's mode, size, mtime and contents.
        fn state(&self) -> BTreeMap<PathBuf, (u32, u64, SystemTime, Vec<u8>)> {
            self.walk()
                .into_iter()
                .map(|p| {
                    let m = fs::symlink_metadata(&p).expect("stat");
                    let body = if m.is_file() {
                        fs::read(&p).expect("read")
                    } else {
                        Vec::new()
                    };
                    let mtime = m.modified().expect("mtime");
                    (p, (m.mode(), m.len(), mtime, body))
                })
                .collect()
        }

        fn chmod_all(&self, dirs: u32, files: u32) {
            // files first, then folders from the deepest up, so the walk can still read them
            for p in self.walk().into_iter().rev() {
                let mode = if p.is_dir() { dirs } else { files };
                fs::set_permissions(&p, fs::Permissions::from_mode(mode)).expect("chmod");
            }
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            self.chmod_all(0o755, 0o644);
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// The access mode and flags of an open descriptor, from /proc/self/fdinfo (octal).
    fn fd_flags(fd: RawFd) -> u32 {
        let info = fs::read_to_string(format!("/proc/self/fdinfo/{fd}")).expect("fdinfo");
        let line = info
            .lines()
            .find_map(|l| l.strip_prefix("flags:"))
            .expect("a flags line");
        u32::from_str_radix(line.trim(), 8).expect("octal flags")
    }

    #[test]
    fn opens_for_reading_only() {
        let tree = Tree::new("flags");
        let mut f = MediaFile::open(&tree.0.join("film.mkv")).expect("open");
        let flags = fd_flags(f.as_raw_fd());
        assert_eq!(
            flags & libc::O_ACCMODE as u32,
            libc::O_RDONLY as u32,
            "{flags:o}"
        );
        assert_ne!(flags & libc::O_CLOEXEC as u32, 0, "{flags:o}");
        for w in [libc::O_CREAT, libc::O_TRUNC, libc::O_APPEND] {
            assert_eq!(flags & w as u32, 0, "{flags:o}");
        }
        let mut head = [0u8; 4];
        f.read_exact(&mut head).expect("read");
        assert_eq!(head, [0x1a, 0x45, 0xdf, 0xa3]);
        assert_eq!(
            f.seek(SeekFrom::End(0)).expect("seek"),
            f.len().expect("len")
        );
    }

    #[test]
    fn refuses_what_is_not_a_regular_file() {
        let tree = Tree::new("kinds");
        let e = MediaFile::open(&tree.0.join("Show")).expect_err("a folder");
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        let e = MediaFile::open(&tree.0.join("missing.mkv")).expect_err("missing");
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn a_read_only_tree_lists_opens_and_stays_as_it_was() {
        let tree = Tree::new("tree");
        tree.chmod_all(0o555, 0o444);
        let before = tree.state();
        let names: Vec<String> = read_dir(&tree.0)
            .expect("list")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
        let deep = tree.0.join("Show/Season 1");
        assert!(metadata(&deep).expect("stat").is_dir());
        assert_eq!(read_dir(&deep).expect("list").count(), 1);
        let mut body = Vec::new();
        MediaFile::open(&deep.join("e01.mkv"))
            .expect("open")
            .read_to_end(&mut body)
            .expect("read");
        assert_eq!(body, b"episode");
        assert_eq!(tree.state(), before, "the tree changed");
    }

    #[test]
    fn a_scratch_folder_is_not_a_mount_point_the_root_and_proc_are() {
        let tree = Tree::new("mount");
        assert!(!is_mount_point(&tree.0).expect("stat"));
        assert!(is_mount_point(Path::new("/")).expect("stat"));
        assert!(is_mount_point(Path::new("/proc")).expect("stat"));
        assert!(is_mount_point(&tree.0.join("missing")).is_err());
        assert!(
            is_mount_point(&tree.0.join("Show")).is_ok_and(|m| !m),
            "by its parent"
        );
    }

    #[test]
    fn a_device_node_is_refused_and_automount_failures_are_known() {
        let e = MediaFile::open(Path::new("/dev/null")).expect_err("a device");
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        for (errno, failed) in [
            (libc::ENODEV, true),
            (libc::EHOSTDOWN, true),
            (libc::ENOENT, false),
            (libc::EIO, false),
            (libc::ETIMEDOUT, false),
        ] {
            let e = io::Error::from_raw_os_error(errno);
            assert_eq!(is_automount_failure(&e), failed, "{e}");
        }
    }
}
