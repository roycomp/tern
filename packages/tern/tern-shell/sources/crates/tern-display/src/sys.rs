// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Binding module: the system calls the display needs (poll, the monotonic clock, fstat, mmap,
//! the kernel's uevent socket), behind safe functions. Built for every target; the libdrm
//! bindings are in `drm`.

use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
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

/// A netlink socket on the kernel's uevents (`NETLINK_KOBJECT_UEVENT`), bound to the
/// kernel's group (1: its own messages, as udev hears them before it adds its own), non-blocking
/// and close-on-exec. Closed on drop.
pub struct UeventSocket(OwnedFd);

/// The kernel's uevent multicast group.
const UEVENT_KERNEL_GROUP: u32 = 1;

fn sockaddr_nl() -> libc::sockaddr_nl {
    // SAFETY: sockaddr_nl is plain integers (family, padding, pid, groups), for which all
    // zeroes is a valid value; it has a private padding field, so it can't be built by name.
    unsafe { std::mem::zeroed() }
}

impl UeventSocket {
    pub fn open() -> io::Result<UeventSocket> {
        // SAFETY: socket(2) with constant arguments; the result is checked before use.
        let fd = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_DGRAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                libc::NETLINK_KOBJECT_UEVENT,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` was just returned by socket(2) and nothing else owns it.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut addr = sockaddr_nl();
        addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
        addr.nl_groups = UEVENT_KERNEL_GROUP;
        // SAFETY: `addr` is a valid sockaddr_nl, alive for the call, and the length is its
        // size; bind only reads it.
        let r = unsafe {
            libc::bind(
                fd.as_raw_fd(),
                (&raw const addr).cast::<libc::sockaddr>(),
                std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
            )
        };
        if r != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(UeventSocket(fd))
    }

    /// One message from the kernel into `buf`: its length, or `None` when nothing waits.
    /// Messages a process sent (a sender other than the kernel, port id 0) are read and
    /// dropped. `ENOBUFS` (the socket's buffer overflowed: messages were lost) is returned
    /// as the error it is.
    pub fn recv(&self, buf: &mut [u8]) -> io::Result<Option<usize>> {
        loop {
            let mut from = sockaddr_nl();
            let mut len = std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t;
            // SAFETY: `buf` is writable for `buf.len()` bytes and `from`/`len` are a
            // sockaddr_nl and its size, all alive for the call; recvfrom writes no more.
            let n = unsafe {
                libc::recvfrom(
                    self.0.as_raw_fd(),
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                    0,
                    (&raw mut from).cast::<libc::sockaddr>(),
                    &mut len,
                )
            };
            if n < 0 {
                let e = io::Error::last_os_error();
                match e.kind() {
                    io::ErrorKind::WouldBlock => return Ok(None),
                    io::ErrorKind::Interrupted => continue,
                    _ => return Err(e),
                }
            }
            if from.nl_pid != 0 {
                continue;
            }
            return Ok(Some(n as usize));
        }
    }
}

impl AsFd for UeventSocket {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

// --- i2c-dev (linux/i2c.h, linux/i2c-dev.h): a read on a DDC bus ---

/// `struct i2c_msg`.
#[repr(C)]
struct I2cMsg {
    addr: u16,
    flags: u16,
    len: u16,
    buf: *mut u8,
}

/// `struct i2c_rdwr_ioctl_data`.
#[repr(C)]
struct I2cRdwrData {
    msgs: *mut I2cMsg,
    nmsgs: u32,
}

const _: () = assert!(std::mem::size_of::<I2cMsg>() == 16);
const _: () = assert!(std::mem::offset_of!(I2cMsg, buf) == 8);
const _: () = assert!(std::mem::size_of::<I2cRdwrData>() == 16);

/// `I2C_RDWR` (`_IO`-style number, no size encoded).
const I2C_RDWR: u32 = 0x0707;
const I2C_M_RD: u16 = 0x0001;

/// Reads `buf.len()` bytes from offset `offset` of the device at `addr` on the bus of `fd`
/// (an i2c-dev node; read-only is enough): one combined transfer, the offset written and the
/// bytes read after a repeated start, as the kernel reads an EDID (drm_edid.c,
/// `drm_do_probe_ddc_edid`). An absent or silent device fails (`EREMOTEIO`, `ENXIO`,
/// `ETIMEDOUT`, as the bus driver says).
pub fn i2c_read_at(fd: BorrowedFd<'_>, addr: u16, offset: u8, buf: &mut [u8]) -> io::Result<()> {
    let len = u16::try_from(buf.len()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut offset = offset;
    let mut msgs = [
        I2cMsg {
            addr,
            flags: 0,
            len: 1,
            buf: &raw mut offset,
        },
        I2cMsg {
            addr,
            flags: I2C_M_RD,
            len,
            buf: buf.as_mut_ptr(),
        },
    ];
    let mut data = I2cRdwrData {
        msgs: msgs.as_mut_ptr(),
        nmsgs: msgs.len() as u32,
    };
    // SAFETY: `fd` is open for the borrow. `data` points at two `i2c_msg`s, laid out as the
    // kernel's (asserted above), whose buffers are `offset` (1 byte, read by the kernel) and
    // `buf` (`len` bytes, written by it); all of them live on this frame for the whole call,
    // and i2c-dev copies them in and out before it returns, keeping no pointer.
    let r = unsafe { libc::ioctl(fd.as_raw_fd(), I2C_RDWR as libc::Ioctl, &raw mut data) };
    if r < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn an_i2c_read_on_something_else_fails_cleanly() {
        // not an i2c-dev node: the ioctl is refused, nothing is read
        let null = std::fs::File::open("/dev/null").unwrap();
        let mut buf = [0xaau8; 8];
        let e = i2c_read_at(null.as_fd(), 0x50, 0, &mut buf).unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::ENOTTY));
        assert_eq!(buf, [0xaa; 8]);
        let mut big = vec![0u8; 70_000];
        assert_eq!(
            i2c_read_at(null.as_fd(), 0x50, 0, &mut big)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn a_uevent_socket_opens_and_has_nothing_to_read_at_once() {
        // the kernel's group is open to every user; on a quiet machine nothing waits, and a
        // read doesn't block
        let s = UeventSocket::open().unwrap();
        let mut buf = [0u8; 8192];
        let t0 = std::time::Instant::now();
        while s.recv(&mut buf).unwrap().is_some() {}
        assert!(t0.elapsed() < Duration::from_secs(1));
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
