// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Binding module: the system calls the display needs (poll, the monotonic clock, fstat, mmap),
//! behind safe functions. Built for every target; the libdrm bindings are in `drm`.

use std::io;
use std::os::fd::RawFd;
use std::ptr::NonNull;
use std::time::Duration;

/// Waits until `fd` is readable or `timeout` passes; `Ok(true)` when readable. EINTR counts as
/// a timeout (the caller loops).
pub fn poll_readable(fd: RawFd, timeout: Duration) -> io::Result<bool> {
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let ms = timeout.as_millis().min(i32::MAX as u128) as libc::c_int;
    // SAFETY: `pfd` is one valid pollfd that outlives the call, and nfds is 1.
    let n = unsafe { libc::poll(&mut pfd, 1, ms) };
    if n < 0 {
        let e = io::Error::last_os_error();
        if e.kind() == io::ErrorKind::Interrupted {
            return Ok(false);
        }
        return Err(e);
    }
    Ok(n > 0 && pfd.revents & libc::POLLIN != 0)
}

/// `CLOCK_MONOTONIC` in microseconds: the clock DRM events (with `DRM_CAP_TIMESTAMP_MONOTONIC`)
/// and ALSA's monotonic timestamps use.
pub fn monotonic_us() -> i64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid timespec the call writes; CLOCK_MONOTONIC always exists on Linux,
    // so the call can't fail.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec * 1_000_000 + ts.tv_nsec / 1000
}

/// The inode of the file behind `fd` (for a dma-buf, unique for its lifetime).
pub fn inode(fd: RawFd) -> io::Result<u64> {
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstat writes a whole `struct stat` to the pointer, which points to space for one;
    // an invalid fd only makes it fail with EBADF.
    let r = unsafe { libc::fstat(fd, st.as_mut_ptr()) };
    if r != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstat returned 0, so it filled the struct.
    let st = unsafe { st.assume_init() };
    Ok(st.st_ino)
}

/// A shared writable mapping of `len` bytes of `fd` at `offset` (a dumb buffer), unmapped on
/// drop.
pub struct Mapping {
    ptr: NonNull<u8>,
    len: usize,
}

// SAFETY: the mapping is plain memory owned by this value alone; nothing about it is tied to
// the thread that made it.
unsafe impl Send for Mapping {}

impl Mapping {
    pub fn new(fd: RawFd, len: usize, offset: u64) -> io::Result<Mapping> {
        if len == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty mapping"));
        }
        let offset = libc::off_t::try_from(offset)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "mapping offset too large"))?;
        // SAFETY: a fresh mapping chosen by the kernel (null address hint) can't overlap any
        // Rust object; the result is checked against MAP_FAILED before use.
        let p = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                offset,
            )
        };
        if p == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let ptr = NonNull::new(p.cast::<u8>()).ok_or_else(|| io::Error::other("mmap gave null"))?;
        Ok(Mapping { ptr, len })
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: the mapping is `len` bytes, readable and writable, valid until drop, and
        // only reachable through `&mut self`, so the slice is the only reference to it.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: `ptr` and `len` are exactly what mmap returned and nothing refers to the
        // memory any more (slices borrow `self`).
        unsafe { libc::munmap(self.ptr.as_ptr().cast(), self.len) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;

    #[test]
    fn clock_moves_forward() {
        let a = monotonic_us();
        std::thread::sleep(Duration::from_millis(2));
        assert!(monotonic_us() - a >= 2000);
    }

    #[test]
    fn inode_and_poll_on_a_pipe() {
        let f = std::fs::File::open("/proc/self/stat").unwrap();
        assert!(inode(f.as_raw_fd()).unwrap() > 0);
        assert!(inode(-1).is_err());
        assert!(poll_readable(f.as_raw_fd(), Duration::from_millis(1)).unwrap());
    }

    #[test]
    fn anonymous_mapping_through_a_memfd() {
        let f = tempfile_like();
        f.set_len(4096).unwrap();
        let mut m = Mapping::new(f.as_raw_fd(), 4096, 0).unwrap();
        m.as_mut_slice()[4095] = 7;
        assert_eq!(m.as_mut_slice()[4095], 7);
        assert!(Mapping::new(f.as_raw_fd(), 0, 0).is_err());
    }

    fn tempfile_like() -> std::fs::File {
        let dir = std::env::temp_dir().join(format!("tern-display-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("map");
        let f = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
        f
    }
}
