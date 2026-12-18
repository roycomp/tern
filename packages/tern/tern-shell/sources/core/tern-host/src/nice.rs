// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A thread's priority: the library's probe of a file (`library::probe`) runs at the
//! lowest, so a probe while a file plays takes only what playback leaves. tern-host's binding
//! module for setpriority(2), beside `signals` (their `unsafe` blocks are the crate's only).

use std::io;

/// The lowest priority, nice 19.
pub(crate) const LOWEST: libc::c_int = 19;

/// Sets the calling thread's nice value to `nice` (Linux gives each thread its own).
pub(crate) fn set_this_thread(nice: libc::c_int) -> io::Result<()> {
    // SAFETY: gettid has no arguments and can't fail.
    let tid = unsafe { libc::gettid() };
    // SAFETY: setpriority only reads its arguments; PRIO_PROCESS with a thread id names that
    // thread alone on Linux; a lower priority needs no privilege.
    let r = unsafe { libc::setpriority(libc::PRIO_PROCESS, tid as libc::id_t, nice) };
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// The calling thread's nice value.
#[cfg(test)]
pub(crate) fn of_this_thread() -> io::Result<libc::c_int> {
    // SAFETY: as above.
    let tid = unsafe { libc::gettid() };
    // getpriority may return -1 as a value: errno set to 0 first tells it from an error
    // SAFETY: errno is the calling thread's own.
    unsafe { *libc::__errno_location() = 0 };
    // SAFETY: getpriority only reads its arguments.
    let v = unsafe { libc::getpriority(libc::PRIO_PROCESS, tid as libc::id_t) };
    let e = io::Error::last_os_error();
    if v == -1 && e.raw_os_error() != Some(0) {
        Err(e)
    } else {
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A thread lowered to nice 19 is at 19; the thread that started it isn't.
    #[test]
    fn a_thread_is_lowered_alone() {
        let before = of_this_thread().expect("this thread's");
        let t = std::thread::spawn(|| {
            set_this_thread(LOWEST).expect("lowered");
            of_this_thread().expect("its own")
        });
        assert_eq!(t.join().expect("the thread"), LOWEST);
        assert_eq!(of_this_thread().expect("this thread's"), before);
    }
}
