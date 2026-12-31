// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The binding module of `tern-input`: every system call and ioctl the crate makes, each
//! behind a safe function. It is the only module of the crate with `unsafe`
//! (docs/tern-shell/architecture.md, "Rules"). The structs mirror the kernel's uapi headers
//! (`linux/cec.h`, `linux/input.h`); their sizes and offsets, and the ioctl numbers, are
//! checked in the tests against values compiled from those headers.

use std::ffi::CString;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;

// --- ioctl numbers (asm-generic/ioctl.h, the layout of x86_64 and aarch64) ---

const IOC_WRITE: u32 = 1;
const IOC_READ: u32 = 2;

const fn ioc(dir: u32, ty: u8, nr: u8, size: usize) -> u32 {
    (dir << 30) | ((size as u32) << 16) | ((ty as u32) << 8) | nr as u32
}

pub const CEC_ADAP_G_CAPS: u32 = ioc(IOC_READ | IOC_WRITE, b'a', 0, size_of::<CecCaps>());
pub const CEC_ADAP_G_PHYS_ADDR: u32 = ioc(IOC_READ, b'a', 1, size_of::<u16>());
pub const CEC_ADAP_G_LOG_ADDRS: u32 = ioc(IOC_READ, b'a', 3, size_of::<CecLogAddrs>());
pub const CEC_ADAP_S_LOG_ADDRS: u32 = ioc(IOC_READ | IOC_WRITE, b'a', 4, size_of::<CecLogAddrs>());
pub const CEC_TRANSMIT: u32 = ioc(IOC_READ | IOC_WRITE, b'a', 5, size_of::<CecMsg>());
pub const CEC_RECEIVE: u32 = ioc(IOC_READ | IOC_WRITE, b'a', 6, size_of::<CecMsg>());
pub const CEC_DQEVENT: u32 = ioc(IOC_READ | IOC_WRITE, b'a', 7, size_of::<CecEvent>());
pub const CEC_S_MODE: u32 = ioc(IOC_WRITE, b'a', 9, size_of::<u32>());
pub const CEC_ADAP_G_CONNECTOR_INFO: u32 = ioc(IOC_READ, b'a', 10, size_of::<CecConnectorInfo>());

pub const EVIOCGRAB: u32 = ioc(IOC_WRITE, b'E', 0x90, size_of::<libc::c_int>());
/// The size of the key bitmap `EVIOCGBIT(EV_KEY, …)` fills: KEY_CNT bits.
pub const KEY_BITS_LEN: usize = 0x300 / 8;
const EVDEV_NAME_LEN: usize = 256;

const fn eviocgbit(ev: u8, len: usize) -> u32 {
    ioc(IOC_READ, b'E', 0x20 + ev, len)
}

const fn eviocgname(len: usize) -> u32 {
    ioc(IOC_READ, b'E', 0x06, len)
}

// --- linux/cec.h structs ---

/// `struct cec_caps`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CecCaps {
    pub driver: [u8; 32],
    pub name: [u8; 32],
    pub available_log_addrs: u32,
    pub capabilities: u32,
    pub version: u32,
}

/// `struct cec_log_addrs`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CecLogAddrs {
    pub log_addr: [u8; 4],
    pub log_addr_mask: u16,
    pub cec_version: u8,
    pub num_log_addrs: u8,
    pub vendor_id: u32,
    pub flags: u32,
    pub osd_name: [u8; 15],
    pub primary_device_type: [u8; 4],
    pub log_addr_type: [u8; 4],
    pub all_device_types: [u8; 4],
    pub features: [[u8; 12]; 4],
}

/// `struct cec_msg`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CecMsg {
    pub tx_ts: u64,
    pub rx_ts: u64,
    pub len: u32,
    pub timeout: u32,
    pub sequence: u32,
    pub flags: u32,
    pub msg: [u8; 16],
    pub reply: u8,
    pub rx_status: u8,
    pub tx_status: u8,
    pub tx_arb_lost_cnt: u8,
    pub tx_nack_cnt: u8,
    pub tx_low_drive_cnt: u8,
    pub tx_error_cnt: u8,
}

/// `struct cec_event`; the union (`state_change`, `lost_msgs`, `raw`) is kept as bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CecEvent {
    pub ts: u64,
    pub event: u32,
    pub flags: u32,
    pub payload: [u8; 64],
}

/// `struct cec_connector_info`; the union is kept as words (`drm.card_no`, `drm.connector_id`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CecConnectorInfo {
    pub kind: u32,
    pub data: [u32; 16],
}

const _: () = assert!(size_of::<CecCaps>() == 76);
const _: () = assert!(size_of::<CecLogAddrs>() == 92);
const _: () = assert!(size_of::<CecMsg>() == 56);
const _: () = assert!(size_of::<CecEvent>() == 80);
const _: () = assert!(size_of::<CecConnectorInfo>() == 68);

impl CecCaps {
    pub fn zeroed() -> CecCaps {
        CecCaps {
            driver: [0; 32],
            name: [0; 32],
            available_log_addrs: 0,
            capabilities: 0,
            version: 0,
        }
    }
}

impl CecLogAddrs {
    pub fn zeroed() -> CecLogAddrs {
        CecLogAddrs {
            log_addr: [0; 4],
            log_addr_mask: 0,
            cec_version: 0,
            num_log_addrs: 0,
            vendor_id: 0,
            flags: 0,
            osd_name: [0; 15],
            primary_device_type: [0; 4],
            log_addr_type: [0; 4],
            all_device_types: [0; 4],
            features: [[0; 12]; 4],
        }
    }
}

impl CecMsg {
    pub fn zeroed() -> CecMsg {
        CecMsg {
            tx_ts: 0,
            rx_ts: 0,
            len: 0,
            timeout: 0,
            sequence: 0,
            flags: 0,
            msg: [0; 16],
            reply: 0,
            rx_status: 0,
            tx_status: 0,
            tx_arb_lost_cnt: 0,
            tx_nack_cnt: 0,
            tx_low_drive_cnt: 0,
            tx_error_cnt: 0,
        }
    }
}

impl CecEvent {
    pub fn zeroed() -> CecEvent {
        CecEvent {
            ts: 0,
            event: 0,
            flags: 0,
            payload: [0; 64],
        }
    }
}

impl CecConnectorInfo {
    pub fn zeroed() -> CecConnectorInfo {
        CecConnectorInfo {
            kind: 0,
            data: [0; 16],
        }
    }
}

// --- the ioctl calls ---

fn check(ret: libc::c_int) -> io::Result<libc::c_int> {
    if ret < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(ret)
    }
}

/// The argument size an ioctl request number encodes (`_IOC_SIZE`).
const fn ioc_size(request: u32) -> usize {
    ((request >> 16) & 0x3fff) as usize
}

/// One ioctl whose argument is a pointer to `T`. Refused unless the request encodes exactly
/// `size_of::<T>()` as its argument size, so the kernel can't be told to read or write past
/// the object (the CEC and evdev handlers copy the size the request encodes).
fn ioctl_with<T>(fd: BorrowedFd<'_>, request: u32, arg: &mut T) -> io::Result<libc::c_int> {
    if ioc_size(request) != std::mem::size_of::<T>() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "ioctl {request:#x} doesn't take a {}-byte argument",
                std::mem::size_of::<T>()
            ),
        ));
    }
    let ptr: *mut T = arg;
    // SAFETY: `fd` is an open descriptor for the length of the borrow. `ptr` comes from a
    // live `&mut T`, valid for reads and writes of `size_of::<T>()` bytes for the whole call,
    // and the check above makes the request's encoded size that same number, so the kernel
    // stays within the object. `T` is plain data (integers and arrays, `repr(C)`), valid for
    // any bytes the kernel writes. The kernel keeps no reference after it returns.
    let ret = unsafe { libc::ioctl(fd.as_raw_fd(), request as libc::Ioctl, ptr) };
    check(ret)
}

pub fn cec_caps(fd: BorrowedFd<'_>) -> io::Result<CecCaps> {
    let mut caps = CecCaps::zeroed();
    ioctl_with(fd, CEC_ADAP_G_CAPS, &mut caps)?;
    Ok(caps)
}

pub fn cec_phys_addr(fd: BorrowedFd<'_>) -> io::Result<u16> {
    let mut pa: u16 = 0;
    ioctl_with(fd, CEC_ADAP_G_PHYS_ADDR, &mut pa)?;
    Ok(pa)
}

pub fn cec_log_addrs(fd: BorrowedFd<'_>) -> io::Result<CecLogAddrs> {
    let mut las = CecLogAddrs::zeroed();
    ioctl_with(fd, CEC_ADAP_G_LOG_ADDRS, &mut las)?;
    Ok(las)
}

/// `CEC_ADAP_S_LOG_ADDRS`; on a non-blocking descriptor it returns while the claim goes on,
/// and the result comes as a state change event.
pub fn cec_set_log_addrs(fd: BorrowedFd<'_>, las: &mut CecLogAddrs) -> io::Result<()> {
    ioctl_with(fd, CEC_ADAP_S_LOG_ADDRS, las).map(|_| ())
}

pub fn cec_set_mode(fd: BorrowedFd<'_>, mode: u32) -> io::Result<()> {
    let mut mode = mode;
    ioctl_with(fd, CEC_S_MODE, &mut mode).map(|_| ())
}

/// `CEC_TRANSMIT`; on a non-blocking descriptor it queues the message and fills in its
/// sequence number, and the result comes back through `CEC_RECEIVE`.
pub fn cec_transmit(fd: BorrowedFd<'_>, msg: &mut CecMsg) -> io::Result<()> {
    ioctl_with(fd, CEC_TRANSMIT, msg).map(|_| ())
}

pub fn cec_receive(fd: BorrowedFd<'_>) -> io::Result<CecMsg> {
    let mut msg = CecMsg::zeroed();
    ioctl_with(fd, CEC_RECEIVE, &mut msg)?;
    Ok(msg)
}

pub fn cec_dequeue_event(fd: BorrowedFd<'_>) -> io::Result<CecEvent> {
    let mut ev = CecEvent::zeroed();
    ioctl_with(fd, CEC_DQEVENT, &mut ev)?;
    Ok(ev)
}

pub fn cec_connector_info(fd: BorrowedFd<'_>) -> io::Result<CecConnectorInfo> {
    let mut info = CecConnectorInfo::zeroed();
    ioctl_with(fd, CEC_ADAP_G_CONNECTOR_INFO, &mut info)?;
    Ok(info)
}

/// `EVIOCGRAB`: while grabbed, the device's events go to this descriptor only (not to the
/// console's keyboard handler). Closing the descriptor releases the grab.
pub fn evdev_grab(fd: BorrowedFd<'_>, grab: bool) -> io::Result<()> {
    let arg: libc::c_ulong = grab.into();
    // SAFETY: `fd` is an open descriptor for the length of the borrow. EVIOCGRAB takes its
    // argument by value (non-zero grabs, zero releases); no memory is passed.
    let ret = unsafe { libc::ioctl(fd.as_raw_fd(), EVIOCGRAB as libc::Ioctl, arg) };
    check(ret).map(|_| ())
}

/// `EVIOCGBIT(ev, len)`: the bitmap of codes the device can send for event type `ev` (0 for
/// the event types themselves). Returns the number of bytes the kernel filled.
pub fn evdev_bits(fd: BorrowedFd<'_>, ev: u8, bits: &mut [u8; KEY_BITS_LEN]) -> io::Result<usize> {
    let ptr = bits.as_mut_ptr();
    // SAFETY: `fd` is an open descriptor for the length of the borrow; the request encodes
    // `KEY_BITS_LEN`, the length of the buffer `ptr` points to, which is borrowed mutably
    // for the call, and the kernel writes at most that many bytes.
    let ret = unsafe {
        libc::ioctl(
            fd.as_raw_fd(),
            eviocgbit(ev, KEY_BITS_LEN) as libc::Ioctl,
            ptr,
        )
    };
    check(ret).map(|n| n as usize)
}

/// `EVIOCGNAME`: the device's name, lossily decoded.
pub fn evdev_name(fd: BorrowedFd<'_>) -> io::Result<String> {
    let mut buf = [0u8; EVDEV_NAME_LEN];
    let ptr = buf.as_mut_ptr();
    // SAFETY: as in `evdev_bits`: the request encodes the buffer's length, the buffer is
    // borrowed mutably for the call, and the kernel writes at most that many bytes.
    let ret = unsafe {
        libc::ioctl(
            fd.as_raw_fd(),
            eviocgname(EVDEV_NAME_LEN) as libc::Ioctl,
            ptr,
        )
    };
    check(ret)?;
    Ok(c_string(&buf))
}

/// A NUL-terminated byte array as a string, lossily decoded.
pub fn c_string(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// Opens a device node non-blocking (and close-on-exec, as std always does).
pub fn open_device(path: &Path, write: bool) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(write)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
}

// --- epoll ---

/// An epoll instance; its descriptor is the one the main loop waits on.
pub struct Epoll {
    fd: OwnedFd,
}

impl Epoll {
    pub fn new() -> io::Result<Epoll> {
        // SAFETY: epoll_create1 takes no pointers; a non-negative result is a new descriptor
        // that nothing else owns, so `OwnedFd` may take it (and close it on drop).
        let fd = check(unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) })?;
        // SAFETY: `fd` was just returned by the kernel and is owned by no one else.
        Ok(Epoll {
            fd: unsafe { OwnedFd::from_raw_fd(fd) },
        })
    }

    pub fn as_fd(&self) -> BorrowedFd<'_> {
        use std::os::fd::AsFd;
        self.fd.as_fd()
    }

    fn ctl(&self, op: libc::c_int, fd: BorrowedFd<'_>, token: u64, events: u32) -> io::Result<()> {
        let mut ev = libc::epoll_event { events, u64: token };
        // SAFETY: both descriptors are open for the call; `ev` is a live epoll_event the
        // kernel only reads during the call.
        let ret = unsafe { libc::epoll_ctl(self.fd.as_raw_fd(), op, fd.as_raw_fd(), &mut ev) };
        check(ret).map(|_| ())
    }

    pub fn add(&self, fd: BorrowedFd<'_>, token: u64, events: u32) -> io::Result<()> {
        self.ctl(libc::EPOLL_CTL_ADD, fd, token, events)
    }

    pub fn delete(&self, fd: BorrowedFd<'_>) -> io::Result<()> {
        self.ctl(libc::EPOLL_CTL_DEL, fd, 0, 0)
    }

    /// Waits up to `timeout_ms` (0: don't wait) and returns the ready tokens with their
    /// event bits. EINTR counts as nothing ready.
    pub fn wait(&self, ready: &mut Vec<(u64, u32)>, timeout_ms: i32) -> io::Result<()> {
        const MAX: usize = 16;
        let mut events = [libc::epoll_event { events: 0, u64: 0 }; MAX];
        // SAFETY: the descriptor is open; `events` is a live array of MAX entries, and the
        // kernel writes at most MAX of them (the count passed).
        let n = unsafe {
            libc::epoll_wait(
                self.fd.as_raw_fd(),
                events.as_mut_ptr(),
                MAX as libc::c_int,
                timeout_ms,
            )
        };
        ready.clear();
        if n < 0 {
            let err = io::Error::last_os_error();
            return if err.kind() == io::ErrorKind::Interrupted {
                Ok(())
            } else {
                Err(err)
            };
        }
        for ev in events.iter().take(n as usize) {
            let (token, bits) = (ev.u64, ev.events);
            ready.push((token, bits));
        }
        Ok(())
    }
}

pub const EPOLLIN: u32 = libc::EPOLLIN as u32;
pub const EPOLLPRI: u32 = libc::EPOLLPRI as u32;
pub const EPOLLERR: u32 = libc::EPOLLERR as u32;
pub const EPOLLHUP: u32 = libc::EPOLLHUP as u32;

// --- inotify ---

/// An inotify instance (non-blocking); events are read as bytes and parsed by
/// `crate::hotplug`.
pub struct Inotify {
    file: File,
}

impl Inotify {
    pub fn new() -> io::Result<Inotify> {
        // SAFETY: inotify_init1 takes no pointers; a non-negative result is a new descriptor
        // owned by no one else.
        let fd = check(unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) })?;
        // SAFETY: `fd` was just returned by the kernel and is owned by no one else.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        Ok(Inotify {
            file: File::from(owned),
        })
    }

    pub fn as_fd(&self) -> BorrowedFd<'_> {
        use std::os::fd::AsFd;
        self.file.as_fd()
    }

    /// Watches `path` for `mask`; returns the watch descriptor.
    pub fn add_watch(&self, path: &Path, mask: u32) -> io::Result<i32> {
        let c_path = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path has a NUL byte"))?;
        // SAFETY: the descriptor is open; `c_path` is a NUL-terminated string that lives
        // for the call, and the kernel copies it.
        let wd = unsafe { libc::inotify_add_watch(self.file.as_raw_fd(), c_path.as_ptr(), mask) };
        check(wd)
    }

    /// Reads pending events into `buf`; Ok(0) when none are pending.
    pub fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        use std::io::Read;
        match self.file.read(buf) {
            Ok(n) => Ok(n),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(0),
            Err(e) => Err(e),
        }
    }
}

// --- timerfd ---

/// A CLOCK_MONOTONIC timer descriptor, armed for an absolute time.
pub struct TimerFd {
    file: File,
}

impl TimerFd {
    pub fn new() -> io::Result<TimerFd> {
        // SAFETY: timerfd_create takes no pointers; a non-negative result is a new
        // descriptor owned by no one else.
        let fd = check(unsafe {
            libc::timerfd_create(
                libc::CLOCK_MONOTONIC,
                libc::TFD_NONBLOCK | libc::TFD_CLOEXEC,
            )
        })?;
        // SAFETY: `fd` was just returned by the kernel and is owned by no one else.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        Ok(TimerFd {
            file: File::from(owned),
        })
    }

    pub fn as_fd(&self) -> BorrowedFd<'_> {
        use std::os::fd::AsFd;
        self.file.as_fd()
    }

    /// Arms the timer for `at` on the monotonic clock, or disarms it.
    pub fn set(&self, at: Option<Duration>) -> io::Result<()> {
        let value = match at {
            // a zero value would disarm: the earliest real time is 1 ns
            Some(at) => timespec(at.max(Duration::from_nanos(1))),
            None => timespec(Duration::ZERO),
        };
        let spec = libc::itimerspec {
            it_interval: timespec(Duration::ZERO),
            it_value: value,
        };
        // SAFETY: the descriptor is open; `spec` is a live itimerspec the kernel only reads;
        // a null old-value pointer is allowed.
        let ret = unsafe {
            libc::timerfd_settime(
                self.file.as_raw_fd(),
                libc::TFD_TIMER_ABSTIME,
                &spec,
                std::ptr::null_mut(),
            )
        };
        check(ret).map(|_| ())
    }

    /// Clears an expiry so the descriptor stops being readable.
    pub fn clear(&mut self) {
        use std::io::Read;
        let mut buf = [0u8; 8];
        let _ = self.file.read(&mut buf);
    }
}

fn timespec(d: Duration) -> libc::timespec {
    libc::timespec {
        tv_sec: d.as_secs().min(i64::MAX as u64) as libc::time_t,
        tv_nsec: d.subsec_nanos() as libc::c_long,
    }
}

/// The monotonic clock (CLOCK_MONOTONIC, the clock of CEC timestamps and of the timer).
pub fn monotonic_now() -> Duration {
    clock(libc::CLOCK_MONOTONIC)
}

/// How long the box has been suspended since its start: CLOCK_BOOTTIME, which goes on through a
/// sleep, less CLOCK_MONOTONIC, which stands still. Grown, the box slept.
pub fn slept() -> Duration {
    let monotonic = clock(libc::CLOCK_MONOTONIC);
    clock(libc::CLOCK_BOOTTIME).saturating_sub(monotonic)
}

fn clock(id: libc::clockid_t) -> Duration {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a live timespec the kernel writes; an unknown clock is an error it returns.
    let ret = unsafe { libc::clock_gettime(id, &mut ts) };
    if ret != 0 {
        return Duration::ZERO;
    }
    Duration::new(
        ts.tv_sec.max(0) as u64,
        ts.tv_nsec.clamp(0, 999_999_999) as u32,
    )
}

/// Waits until one of `fds` is readable (or has an exceptional condition, as CEC events
/// do), or for `timeout` (None: no limit). Returns which are ready; EINTR counts as none.
pub fn wait_readable(fds: &[BorrowedFd<'_>], timeout: Option<Duration>) -> io::Result<Vec<bool>> {
    let mut polls: Vec<libc::pollfd> = fds
        .iter()
        .map(|fd| libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN | libc::POLLPRI,
            revents: 0,
        })
        .collect();
    let timeout_ms: libc::c_int = match timeout {
        None => -1,
        Some(t) => {
            // round up, so a deadline is never missed by a fraction of a millisecond
            let ms = t.as_micros().div_ceil(1000);
            ms.min(libc::c_int::MAX as u128) as libc::c_int
        }
    };
    // SAFETY: `polls` is a live array of `polls.len()` pollfd structs for the call; the
    // descriptors in it are borrowed (open) for the call.
    let n = unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as libc::nfds_t, timeout_ms) };
    if n < 0 {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            return Ok(vec![false; fds.len()]);
        }
        return Err(err);
    }
    Ok(polls.iter().map(|p| p.revents != 0).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsFd;

    #[test]
    fn every_ioctl_argument_matches_its_request() {
        use std::mem::size_of;
        assert_eq!(ioc_size(CEC_ADAP_G_CAPS), size_of::<CecCaps>());
        assert_eq!(ioc_size(CEC_ADAP_G_PHYS_ADDR), size_of::<u16>());
        assert_eq!(ioc_size(CEC_ADAP_G_LOG_ADDRS), size_of::<CecLogAddrs>());
        assert_eq!(ioc_size(CEC_ADAP_S_LOG_ADDRS), size_of::<CecLogAddrs>());
        assert_eq!(ioc_size(CEC_S_MODE), size_of::<u32>());
        assert_eq!(ioc_size(CEC_TRANSMIT), size_of::<CecMsg>());
        assert_eq!(ioc_size(CEC_RECEIVE), size_of::<CecMsg>());
        assert_eq!(ioc_size(CEC_DQEVENT), size_of::<CecEvent>());
        assert_eq!(
            ioc_size(CEC_ADAP_G_CONNECTOR_INFO),
            size_of::<CecConnectorInfo>()
        );
    }

    #[test]
    fn a_mismatched_ioctl_is_refused_before_the_kernel() {
        let file = std::fs::File::open("/dev/null").expect("/dev/null");
        let mut small = 0u8;
        let err = ioctl_with(file.as_fd(), CEC_ADAP_G_CAPS, &mut small).expect_err("refused");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }
    use std::mem::offset_of;

    /// The values a C program printed from the kernel's uapi headers (`linux/cec.h`,
    /// `linux/input.h`), built for x86_64 with gcc and for aarch64 with the toolchain's
    /// aarch64-libreelec-linux-gnu-gcc against the sysroot: both gave the same numbers.
    #[test]
    fn ioctl_numbers_match_the_uapi_header() {
        assert_eq!(CEC_ADAP_G_CAPS, 0xc04c_6100);
        assert_eq!(CEC_ADAP_G_PHYS_ADDR, 0x8002_6101);
        assert_eq!(CEC_ADAP_G_LOG_ADDRS, 0x805c_6103);
        assert_eq!(CEC_ADAP_S_LOG_ADDRS, 0xc05c_6104);
        assert_eq!(CEC_TRANSMIT, 0xc038_6105);
        assert_eq!(CEC_RECEIVE, 0xc038_6106);
        assert_eq!(CEC_DQEVENT, 0xc050_6107);
        assert_eq!(CEC_S_MODE, 0x4004_6109);
        assert_eq!(CEC_ADAP_G_CONNECTOR_INFO, 0x8044_610a);
        assert_eq!(EVIOCGRAB, 0x4004_4590);
        assert_eq!(eviocgbit(0, 4), 0x8004_4520);
        assert_eq!(eviocgbit(1, 96), 0x8060_4521);
        assert_eq!(eviocgname(256), 0x8100_4506);
    }

    #[test]
    fn struct_layouts_match_the_uapi_header() {
        assert_eq!(offset_of!(CecLogAddrs, log_addr_mask), 4);
        assert_eq!(offset_of!(CecLogAddrs, cec_version), 6);
        assert_eq!(offset_of!(CecLogAddrs, num_log_addrs), 7);
        assert_eq!(offset_of!(CecLogAddrs, vendor_id), 8);
        assert_eq!(offset_of!(CecLogAddrs, flags), 12);
        assert_eq!(offset_of!(CecLogAddrs, osd_name), 16);
        assert_eq!(offset_of!(CecLogAddrs, primary_device_type), 31);
        assert_eq!(offset_of!(CecLogAddrs, log_addr_type), 35);
        assert_eq!(offset_of!(CecLogAddrs, all_device_types), 39);
        assert_eq!(offset_of!(CecLogAddrs, features), 43);
        assert_eq!(offset_of!(CecMsg, len), 16);
        assert_eq!(offset_of!(CecMsg, timeout), 20);
        assert_eq!(offset_of!(CecMsg, sequence), 24);
        assert_eq!(offset_of!(CecMsg, flags), 28);
        assert_eq!(offset_of!(CecMsg, msg), 32);
        assert_eq!(offset_of!(CecMsg, reply), 48);
        assert_eq!(offset_of!(CecMsg, rx_status), 49);
        assert_eq!(offset_of!(CecMsg, tx_status), 50);
        assert_eq!(offset_of!(CecMsg, tx_arb_lost_cnt), 51);
        assert_eq!(offset_of!(CecMsg, tx_error_cnt), 54);
        assert_eq!(offset_of!(CecEvent, event), 8);
        assert_eq!(offset_of!(CecEvent, flags), 12);
        assert_eq!(offset_of!(CecEvent, payload), 16);
        assert_eq!(offset_of!(CecCaps, available_log_addrs), 64);
        assert_eq!(offset_of!(CecCaps, capabilities), 68);
        assert_eq!(offset_of!(CecCaps, version), 72);
        assert_eq!(size_of::<libc::input_event>(), 24);
    }

    #[test]
    fn c_strings() {
        assert_eq!(c_string(b"vc4-hdmi-0\0\0\0"), "vc4-hdmi-0");
        assert_eq!(c_string(b"no terminator"), "no terminator");
        assert_eq!(c_string(b"\0"), "");
    }

    #[test]
    fn the_clock_moves_forward() {
        let a = monotonic_now();
        let b = monotonic_now();
        // however long this machine has slept, not in between
        assert!(slept().abs_diff(slept()) < Duration::from_millis(100));
        assert!(b >= a);
        assert!(a > Duration::ZERO);
    }

    #[test]
    fn timer_fires_and_clears() {
        let mut timer = TimerFd::new().expect("timerfd");
        timer.set(Some(monotonic_now())).expect("arm");
        let ready = wait_readable(&[timer.as_fd()], Some(Duration::from_secs(2))).expect("poll");
        assert_eq!(ready, vec![true]);
        timer.clear();
        let ready = wait_readable(&[timer.as_fd()], Some(Duration::ZERO)).expect("poll");
        assert_eq!(ready, vec![false]);
        timer.set(None).expect("disarm");
    }
}
