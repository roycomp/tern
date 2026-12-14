// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Binding module: the monotonic clock (the one the display's flip timestamps use), poll on
//! one fd, and `_exit` for the watchdog.

use std::io;
use std::os::fd::{AsRawFd, BorrowedFd};

/// `CLOCK_MONOTONIC` in nanoseconds: the clock of the DRM flip events (vc4 reports monotonic
/// timestamps) and of everything the program measures.
pub fn monotonic_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid timespec for the call to fill, and CLOCK_MONOTONIC exists on
    // every Linux.
    let r = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    if r != 0 {
        return 0;
    }
    u64::try_from(ts.tv_sec).unwrap_or(0) * 1_000_000_000 + u64::try_from(ts.tv_nsec).unwrap_or(0)
}

/// Waits up to `timeout_ms` (0: don't wait) for `fd` to be readable: `Ok(true)` when it is.
/// A signal ends the wait early as `Ok(false)`; the caller loops on its own deadline.
pub fn poll_readable(fd: BorrowedFd<'_>, timeout_ms: i32) -> io::Result<bool> {
    let mut pfd = libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `pfd` is one valid pollfd that outlives the call, and nfds is 1; the fd is
    // borrowed, so open for the call.
    let n = unsafe { libc::poll(&mut pfd, 1, timeout_ms.max(0)) };
    if n < 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::EINTR) {
            return Ok(false);
        }
        return Err(e);
    }
    Ok(n > 0 && pfd.revents & (libc::POLLIN | libc::POLLERR | libc::POLLHUP) != 0)
}

/// Ends the process at once with `code`: no destructor, no atexit handler, no flush. For the
/// watchdog, when the main thread is stuck in a driver call; the kernel closes every fd,
/// which drops DRM master and removes the program's framebuffers.
pub fn exit_now(code: i32) -> ! {
    // SAFETY: _exit never returns and touches none of the program's memory; whatever another
    // thread is doing is cut off by the process ending, which is the point.
    unsafe { libc::_exit(code) }
}
