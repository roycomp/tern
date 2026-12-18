// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The stop signals: SIGTERM (systemd stopping the service) and SIGINT (Ctrl-C in a
//! terminal). They are blocked and then taken with sigtimedwait(2) (`--play`), or read from
//! a signalfd(2) that the main loop polls with its other descriptors (the normal mode): in
//! normal code, instead of in a signal handler, where almost nothing is allowed. This is
//! tern-host's binding module for signals: its `unsafe` blocks and `nice`'s are the only ones
//! in the crate (and the binary, `tern-shell`, has none).

use std::fs::File;
use std::io::{self, Read};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, FromRawFd, OwnedFd};
use std::ptr;
use std::time::Duration;

const STOP: [libc::c_int; 2] = [libc::SIGTERM, libc::SIGINT];

/// The stop signals, blocked: what the binary hands to `normal` and `play`.
pub struct StopSignals {
    set: libc::sigset_t,
}

impl StopSignals {
    /// Blocks the stop signals in the calling thread. Call it before any other thread starts:
    /// new threads inherit the mask, so a stop signal stays pending until `wait` takes it.
    pub fn block() -> io::Result<Self> {
        let mut set = MaybeUninit::<libc::sigset_t>::uninit();
        // SAFETY: sigemptyset only writes the set behind the pointer, which points to space
        // for a sigset_t; after it returns the set is initialised (it cannot fail on a valid
        // pointer).
        let mut set = unsafe {
            libc::sigemptyset(set.as_mut_ptr());
            set.assume_init()
        };
        for signal in STOP {
            // SAFETY: `set` is an initialised sigset_t and `signal` a valid signal number.
            unsafe { libc::sigaddset(&mut set, signal) };
        }
        // SAFETY: `set` is initialised and outlives the call; a null old-mask pointer is
        // allowed and means the old mask is not returned.
        let err = unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &set, ptr::null_mut()) };
        if err != 0 {
            return Err(io::Error::from_raw_os_error(err));
        }
        Ok(Self { set })
    }

    /// Waits at most `timeout` for a stop signal: its name, or `None` when none came.
    pub(crate) fn wait_timeout(&self, timeout: Duration) -> io::Result<Option<&'static str>> {
        let ts = libc::timespec {
            tv_sec: timeout.as_secs().min(i32::MAX as u64) as libc::time_t,
            tv_nsec: libc::c_long::from(timeout.subsec_nanos() as i32),
        };
        // SAFETY: `self.set` is an initialised sigset_t and `ts` a valid timespec, both
        // outliving the call; a null siginfo pointer is allowed (the details aren't wanted).
        let signal = unsafe { libc::sigtimedwait(&self.set, ptr::null_mut(), &ts) };
        if signal < 0 {
            let err = io::Error::last_os_error();
            return match err.raw_os_error() {
                Some(libc::EAGAIN) | Some(libc::EINTR) => Ok(None),
                _ => Err(err),
            };
        }
        Ok(Some(name(signal)))
    }
}

/// The stop signals as a descriptor: readable while one is pending.
pub(crate) struct SignalFd {
    file: File,
}

/// `struct signalfd_siginfo` is 128 bytes; a read must offer room for one whole.
const SIGINFO_LEN: usize = 128;
const _: () = assert!(size_of::<libc::signalfd_siginfo>() == SIGINFO_LEN);

impl StopSignals {
    /// A descriptor for the stop signals (non-blocking, close-on-exec). The signals stay
    /// blocked, so they wait for it instead of ending the process.
    pub(crate) fn fd(&self) -> io::Result<SignalFd> {
        // SAFETY: `self.set` is an initialised sigset_t that outlives the call; -1 asks for a
        // new descriptor and the flags are valid signalfd flags.
        let fd = unsafe { libc::signalfd(-1, &self.set, libc::SFD_NONBLOCK | libc::SFD_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: signalfd returned a new descriptor that nothing else owns; the OwnedFd
        // takes it and closes it once.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        Ok(SignalFd {
            file: File::from(owned),
        })
    }
}

impl SignalFd {
    /// The pending stop signal's name, or `None` when none is pending. Never blocks.
    pub(crate) fn take(&self) -> io::Result<Option<&'static str>> {
        let mut info = [0u8; SIGINFO_LEN];
        match (&self.file).read(&mut info) {
            // ssi_signo, the struct's first field (a u32)
            Ok(n) if n >= 4 => {
                let signo = u32::from_ne_bytes([info[0], info[1], info[2], info[3]]);
                Ok(Some(name(signo as libc::c_int)))
            }
            Ok(_) => Ok(None),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(None),
            Err(e) => Err(e),
        }
    }
}

impl AsFd for SignalFd {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
}

fn name(signal: libc::c_int) -> &'static str {
    match signal {
        libc::SIGTERM => "SIGTERM",
        libc::SIGINT => "SIGINT",
        _ => "a stop signal",
    }
}

/// Raises `signal` in the calling thread only (tests: a stop without touching the rest of
/// the test process). Call `StopSignals::block` in the thread first.
#[cfg(test)]
pub(crate) fn raise_here(signal: libc::c_int) {
    // SAFETY: pthread_self is always valid for the calling thread; the signal is blocked
    // there (StopSignals::block ran first), so it stays pending instead of being
    // delivered, and only this thread can take it.
    let err = unsafe { libc::pthread_kill(libc::pthread_self(), signal) };
    assert_eq!(err, 0, "pthread_kill");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_signal_is_held_until_taken_and_named() {
        let stop = StopSignals::block().expect("the mask can be set");
        assert_eq!(
            stop.wait_timeout(Duration::from_millis(10)).ok(),
            Some(None),
            "nothing pending yet"
        );
        raise_here(libc::SIGTERM);
        assert_eq!(
            stop.wait_timeout(Duration::from_secs(1)).ok(),
            Some(Some("SIGTERM"))
        );
        raise_here(libc::SIGINT);
        assert_eq!(
            stop.wait_timeout(Duration::from_secs(1)).ok(),
            Some(Some("SIGINT"))
        );
        assert_eq!(
            stop.wait_timeout(Duration::ZERO).ok(),
            Some(None),
            "each signal taken once"
        );
    }

    #[test]
    fn the_signal_descriptor_becomes_readable_and_names_the_signal() {
        let stop = StopSignals::block().expect("the mask can be set");
        let fd = stop.fd().expect("signalfd");
        assert_eq!(fd.take().ok(), Some(None), "nothing pending, no wait");
        let ready = tern_input::wait_readable(&[fd.as_fd()], Some(Duration::ZERO)).expect("poll");
        assert_eq!(ready, vec![false]);
        raise_here(libc::SIGTERM);
        let ready =
            tern_input::wait_readable(&[fd.as_fd()], Some(Duration::from_secs(1))).expect("poll");
        assert_eq!(ready, vec![true]);
        assert_eq!(fd.take().ok(), Some(Some("SIGTERM")));
        assert_eq!(fd.take().ok(), Some(None), "taken once");
    }
}
